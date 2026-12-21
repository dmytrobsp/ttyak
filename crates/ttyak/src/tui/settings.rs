//! Local preferences in `settings.toml` (next to the profiles), edited in the preferences
//! menu. Slack-side preferences (notification levels, keywords) live on Slack instead.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub messages: Messages,
    pub region: Region,
    pub notifications: Notifications,
    pub audio: Audio,
    pub video: Video,
    pub huddle: Huddle,
    pub which_key: WhichKey,
    pub threads: Threads,
    pub updates: Updates,
}

/// The check for a new version of ttyak (a plain GET of the site's `latest.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Check at all.
    pub check: bool,
    /// At most this often, in seconds.
    pub check_every_secs: u64,
    /// The check gives up after this many seconds without an answer.
    pub check_timeout_secs: u64,
    /// The update screen's download gives up after this many seconds without data.
    pub download_timeout_secs: u64,
}

impl Default for Updates {
    fn default() -> Self {
        Updates { check: true, check_every_secs: 86400, check_timeout_secs: 10, download_timeout_secs: 30 }
    }
}

/// The Threads view (Ctrl+T).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Threads {
    /// A thread in the feed is marked read once its block (its unread replies, when it is taller
    /// than the view) has been on screen this long, in seconds; 0: only when it is opened or
    /// replied to.
    pub read_after_secs: u32,
}

impl Default for Threads {
    fn default() -> Self {
        Threads { read_after_secs: 2 }
    }
}

/// The panel of next keys while a key sequence is under way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhichKey {
    pub show: bool,
    /// "bottom-right", "bottom-left", "top-right" or "top-left" of the screen above the status line.
    pub corner: String,
    /// It opens this long after the last key, in seconds (0: at once).
    pub delay_secs: f32,
    /// At most this much of the screen's height, in percent; then it pages.
    pub max_height_percent: u16,
    /// An icon before each label.
    pub icons: bool,
}

impl Default for WhichKey {
    fn default() -> Self {
        WhichKey { show: true, corner: "bottom-right".into(), delay_secs: 0.4, max_height_percent: 50, icons: true }
    }
}

/// Sounds for huddle events: a name from `sound::HUDDLE_SOUNDS`, "off" for none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Huddle {
    /// When you join (once the huddle is connected).
    pub join_sound: String,
    /// While you are in it: when someone else joins, and when someone leaves.
    pub someone_joined: String,
    pub someone_left: String,
    /// A huddle invitation rings with this (from `sound::RING_SOUNDS`) until you answer,
    /// for at most `ring_timeout_secs`; then, with `auto_decline`, it is declined on Slack.
    pub ring_sound: String,
    pub ring_timeout_secs: u32,
    pub auto_decline: bool,
    /// When you have been the only one in a huddle for `alone_secs`, a quiet melody (from
    /// `sound::ALONE_SOUNDS`) loops until someone joins or you leave.
    pub alone_sound: String,
    pub alone_secs: u32,
}

impl Default for Huddle {
    fn default() -> Self {
        Huddle { join_sound: "rise".into(), someone_joined: "pop".into(), someone_left: "fall".into(), ring_sound: "ring".into(), ring_timeout_secs: 30, auto_decline: false, alone_sound: "lullaby".into(), alone_secs: 300 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    /// The camera for huddles (part of its name or path); none chosen: the camera stays off.
    pub camera: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// No blank rows between authors.
    pub compact: bool,
    /// Colour theme: dark, light or terminal (the terminal's own colours).
    pub theme: String,
    /// Channels and DMs without a message for this many days leave the sidebar (starred, unread
    /// and open ones stay; Ctrl+K still finds them); 0 keeps them all.
    pub hide_inactive_days: u32,
    /// A theme of its own for some workspaces (team id → theme), to tell them apart.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub workspace_themes: std::collections::BTreeMap<String, String>,
}

impl Appearance {
    /// The theme for the workspace `team`.
    pub fn theme_for(&self, team: &str) -> &str {
        self.workspace_themes.get(team).unwrap_or(&self.theme)
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { compact: false, theme: "dark".into(), hide_inactive_days: 30, workspace_themes: Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Messages {
    /// Image thumbnails in the message list.
    pub inline_images: bool,
    /// Profile pictures next to names.
    pub avatars: bool,
    /// Profile pictures two rows tall (beside the name and the first line), the text indented.
    pub large_avatars: bool,
    /// A previewed channel (one you are not in gets no live events) is fetched again this
    /// often, in seconds; 0 turns it off.
    pub preview_refresh_secs: u32,
    /// Slack pushes people's status changes; as a safety net under that (and on the `rtm.connect`
    /// fallback, which gets none) the people shown (the sidebar's DMs and group DMs, the authors in
    /// the open conversation and thread) are looked up again this often, in seconds; 0 turns it off.
    pub status_refresh_secs: u32,
    /// Show emoji as `:name:` instead of the character.
    pub emoji_as_names: bool,
    /// Where `s` saves files first (`~` is home); empty: the downloads folder.
    /// `TTYAK_DOWNLOAD_DIR` wins over it.
    pub save_dir: String,
    /// Draw the workspace's own (picture) emoji as pictures in messages and reactions, where
    /// the terminal draws pictures; else they show as `:name:`.
    pub custom_emoji_pictures: bool,
    /// How pictures are drawn: "auto" (asked from the terminal) or one of
    /// [`super::media::GRAPHICS`]; `TTYAK_GRAPHICS` wins over it.
    pub graphics: String,
    /// Keys move the views in short eased glides; off, every move lands at once (the same places either way).
    pub smooth_scrolling: bool,
    /// A message whose text runs longer than this many lines shows that many, the rest behind a key; 0: never.
    pub collapse_lines: u32,
}

impl Default for Messages {
    fn default() -> Self {
        Messages { inline_images: true, avatars: true, large_avatars: false, preview_refresh_secs: 15, status_refresh_secs: 600, emoji_as_names: false, custom_emoji_pictures: true, save_dir: String::new(), graphics: "auto".into(), smooth_scrolling: true, collapse_lines: 12 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Region {
    /// 24-hour clock (else 12-hour with am/pm).
    pub clock_24h: bool,
    /// Day separators, as a strftime pattern.
    pub date_format: String,
    /// IANA time zone for shown times (e.g. `Europe/Kyiv`); empty: the system's.
    pub timezone: String,
    /// Interface language: `en`, or the code of a file in `locales/`.
    pub language: String,
}

impl Default for Region {
    fn default() -> Self {
        Region { clock_24h: true, date_format: "%A, %B %-d".into(), timezone: String::new(), language: "en".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    /// Desktop notifications at all.
    pub desktop: bool,
    /// Sound with each notification: off, chime, ping, knock, or system (the desktop's).
    pub sound: String,
    /// The terminal's bell with a notification while the terminal is not focused (an urgency hint).
    pub bell: bool,
    /// The read/unread mark (○ ● ◆) in the terminal's tab title.
    pub title_mark: bool,
    /// No interruption while the system's do-not-disturb is on (where ttyak can ask: swaync, mako, dunst, GNOME, KDE).
    pub follow_system_dnd: bool,
    /// How loud notification and huddle sounds play, in percent. (Before 0.12 it was `[audio] sound_volume`, which is
    /// still read when this one is absent: see [`Settings::parse`].)
    pub sound_volume: u32,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications { desktop: true, sound: "off".into(), bell: false, title_mark: true, follow_system_dnd: true, sound_volume: 100 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    /// Microphone and speaker (part of a device id or name); `TTYAK_AUDIO_INPUT` /
    /// `TTYAK_AUDIO_OUTPUT` win over these.
    pub input: Option<String>,
    pub output: Option<String>,
    /// Huddle playback volume, in percent.
    pub huddle_volume: u32,
    /// Microphone gain, in percent.
    pub mic_gain: u32,
    /// The microphone sends silence while quieter than this (dBFS); unset: always on.
    pub speaking_threshold_db: Option<i32>,
    /// RNNoise noise suppression on the microphone.
    pub noise_suppression: bool,
    /// Remove what the speaker plays from the microphone (AEC3).
    pub echo_cancellation: bool,
}

impl Default for Audio {
    fn default() -> Self {
        Audio { input: None, output: None, huddle_volume: 100, mic_gain: 100, speaking_threshold_db: None, noise_suppression: false, echo_cancellation: true }
    }
}

impl Audio {
    /// How the microphone is processed in a huddle.
    pub fn mic_config(&self) -> huddle::devices::MicConfig {
        huddle::devices::MicConfig { gain: self.mic_gain as f32 / 100.0, gate_db: self.speaking_threshold_db.map(|d| d as f32), suppress_noise: self.noise_suppression, cancel_echo: self.echo_cancellation }
    }
}

impl Settings {
    /// strftime pattern for times of day.
    pub fn time_format(&self) -> &'static str {
        if self.region.clock_24h { "%H:%M" } else { "%-I:%M %p" }
    }

    /// The device to use for `env` (the environment variable wins over the setting).
    pub fn device(env: &str, setting: &Option<String>) -> Option<String> {
        std::env::var(env).ok().filter(|v| !v.is_empty()).or_else(|| setting.clone().filter(|v| !v.is_empty()))
    }

    /// The settings in `text`. The notification sound's volume used to be `[audio] sound_volume`: a file that has it and
    /// no `[notifications] sound_volume` keeps its value (saving writes the new place).
    pub fn parse(text: &str) -> Result<Settings, String> {
        let mut s: Settings = toml::from_str(text).map_err(|e| e.to_string())?;
        let old: OldVolume = toml::from_str(text).map_err(|e| e.to_string())?;
        if let (None, Some(volume)) = (old.notifications.sound_volume, old.audio.sound_volume) {
            s.notifications.sound_volume = volume;
        }
        Ok(s)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}

/// The two places the notification sound's volume was or is kept, read apart from [`Settings`].
#[derive(Default, Deserialize)]
#[serde(default)]
struct OldVolume {
    audio: VolumeKey,
    notifications: VolumeKey,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct VolumeKey {
    sound_volume: Option<u32>,
}

pub fn config_path() -> Option<std::path::PathBuf> {
    super::keymap::config_path().map(|p| p.with_file_name("settings.toml"))
}

/// The saved settings, or the defaults and why the file could not be used.
pub fn load() -> (Settings, Option<String>) {
    let Some(path) = config_path() else { return (Settings::default(), None) };
    match std::fs::read_to_string(&path) {
        Ok(text) => match Settings::parse(&text) {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(format!("settings.toml: {e}"))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), None),
        Err(e) => (Settings::default(), Some(format!("cannot read settings.toml: {e}"))),
    }
}

pub fn save(settings: &Settings) -> Result<std::path::PathBuf, String> {
    let path = config_path().ok_or("no config directory")?;
    save_to(&path, &settings.to_toml())?;
    Ok(path)
}

/// Writes `text` to `path`: a file or folder ttyak makes here is owner-only; one that exists keeps its mode (the user's
/// own choice).
fn save_to(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.exists()) {
        slack_core::session::create_private_dir(dir).map_err(|e| e.to_string())?;
    }
    let made = !path.exists();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path).map_err(|e| e.to_string())?, text.as_bytes()).map_err(|e| e.to_string())?;
    if made {
        slack_core::session::owner_only_or_log(path, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn settings_ttyak_makes_are_owner_only_ones_that_exist_keep_their_mode() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let root = std::env::temp_dir().join(format!("ttyak-settings-modes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("config").join("ttyak").join("settings.toml");
        save_to(&file, "a = 1\n").unwrap();
        assert_eq!((mode(file.parent().unwrap()), mode(&file)), (0o700, 0o600));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        save_to(&file, "a = 2\n").unwrap();
        assert_eq!(mode(&file), 0o640, "the user's own choice stays");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a = 2\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn partial_files_keep_the_other_defaults() {
        let s = Settings::parse("[region]\nclock_24h = false\n[messages]\navatars = false\n").unwrap();
        assert!(!s.region.clock_24h && !s.messages.avatars);
        assert!(s.messages.inline_images && s.notifications.desktop && s.region.date_format == "%A, %B %-d");
        assert_eq!(s.time_format(), "%-I:%M %p");
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
        let s = Settings::parse("[which_key]\ndelay_secs = 0\n").unwrap();
        assert_eq!((s.which_key.show, s.which_key.corner.as_str(), s.which_key.delay_secs, s.which_key.max_height_percent, s.which_key.icons), (true, "bottom-right", 0.0, 50, true));
        assert!(Settings::parse("[region]\nclock_24h = \"yes\"").is_err());
    }

    #[test]
    fn updates_default_without_the_section() {
        let s = Settings::parse("[region]\nclock_24h = false\n").unwrap();
        assert_eq!(s.updates, Updates { check: true, check_every_secs: 86400, check_timeout_secs: 10, download_timeout_secs: 30 });
        let s = Settings::parse("[updates]\ncheck = false\n").unwrap();
        assert_eq!((s.updates.check, s.updates.check_every_secs, s.updates.check_timeout_secs, s.updates.download_timeout_secs), (false, 86400, 10, 30));
        assert!(Settings::default().to_toml().contains("[updates]\ncheck = true\ncheck_every_secs = 86400\ncheck_timeout_secs = 10\ndownload_timeout_secs = 30\n"), "{}", Settings::default().to_toml());
    }

    #[test]
    fn the_sound_volume_moved_to_notifications() {
        // An old file: the volume under [audio] only.
        let s = Settings::parse("[audio]\nsound_volume = 40\n[notifications]\ndesktop = false\n").unwrap();
        assert_eq!((s.notifications.sound_volume, s.notifications.desktop), (40, false));
        // The new place wins when both are there.
        let s = Settings::parse("[audio]\nsound_volume = 40\n[notifications]\nsound_volume = 70\n").unwrap();
        assert_eq!(s.notifications.sound_volume, 70);
        assert_eq!(Settings::parse("").unwrap().notifications.sound_volume, 100);
        // Saved in the new place only; read back as it was.
        let mut s = Settings::parse("[audio]\nsound_volume = 40\n").unwrap();
        let text = s.to_toml();
        assert!(!text.contains("[audio]\nsound_volume") && text.contains("sound_volume = 40"), "{text}");
        assert_eq!(text.matches("sound_volume").count(), 1, "{text}");
        assert_eq!(Settings::parse(&text).unwrap().notifications.sound_volume, 40);
        s.notifications.sound_volume = 80;
        assert_eq!(Settings::parse(&s.to_toml()).unwrap(), s);
        assert!(Settings::parse("[audio]\nsound_volume = \"loud\"").is_err());
    }

    #[test]
    fn round_trip() {
        let mut s = Settings::default();
        s.appearance.compact = true;
        s.audio.output = Some("USB".into());
        s.audio.speaking_threshold_db = Some(-45);
        assert_eq!(Settings::parse(&s.to_toml()).unwrap(), s);
    }

    #[test]
    fn messages_defaults() {
        let s = Settings::default();
        assert_eq!((s.messages.smooth_scrolling, s.messages.collapse_lines), (true, 12));
        // A file from before them still loads, with them on.
        let s = Settings::parse("[messages]\navatars = false\n").unwrap();
        assert_eq!((s.messages.avatars, s.messages.smooth_scrolling, s.messages.collapse_lines), (false, true, 12));
        let mut s = Settings::default();
        (s.messages.smooth_scrolling, s.messages.collapse_lines) = (false, 0);
        let text = s.to_toml();
        assert!(text.contains("smooth_scrolling = false\n") && text.contains("collapse_lines = 0\n"), "{text}");
        assert_eq!(Settings::parse(&text).unwrap(), s);
    }

    #[test]
    fn audio_defaults_and_mic_config() {
        let s = Settings::parse("[audio]\nmic_gain = 150\n").unwrap();
        assert_eq!((s.audio.huddle_volume, s.notifications.sound_volume, s.audio.speaking_threshold_db, s.audio.noise_suppression), (100, 100, None, false));
        let cfg = s.audio.mic_config();
        assert_eq!((cfg.gain, cfg.gate_db, cfg.suppress_noise, cfg.cancel_echo), (1.5, None, false, true), "echo cancellation is on by default");
        let s = Settings::parse("[audio]\nspeaking_threshold_db = -40\nnoise_suppression = true\necho_cancellation = false\n").unwrap();
        assert_eq!(s.audio.mic_config(), huddle::devices::MicConfig { gain: 1.0, gate_db: Some(-40.0), suppress_noise: true, cancel_echo: false });
    }
}
