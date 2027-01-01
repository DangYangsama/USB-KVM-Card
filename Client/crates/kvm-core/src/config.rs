//! Versioned JSON config; unknown newer schemas are rejected.

use serde::{Deserialize, Serialize};

use crate::geometry::DisplayMode;
use crate::mouse::MouseMode;
use crate::shortcut::{default_presets, Preset, MAX_CHORD_KEYS};

pub const SCHEMA_VERSION: u32 = 1;

pub const FILE_NAME: &str = "config.json";

pub const MAX_PRESETS: usize = 24;

pub const RELATIVE_SENSITIVITY_MIN: f32 = 0.2;
pub const RELATIVE_SENSITIVITY_MAX: f32 = 4.0;
pub const RELATIVE_SENSITIVITY_DEFAULT: f32 = 1.0;

/// Pointer protocol preference; Auto follows the firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseModePref {
    #[default]
    Auto,
    Absolute,
    Relative,
}

impl MouseModePref {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Absolute, Self::Relative];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Absolute => "Absolute",
            Self::Relative => "Relative",
        }
    }

    pub const fn resolve(self, firmware_relative: bool) -> MouseMode {
        match self {
            Self::Auto => {
                if firmware_relative {
                    MouseMode::Relative
                } else {
                    MouseMode::Absolute
                }
            }
            Self::Absolute => MouseMode::Absolute,
            Self::Relative => MouseMode::Relative,
        }
    }
}

/// Slider, panel and `validate` share this range; divergent limits overwrote the applied width.
pub const PANEL_WIDTH_MIN: f32 = 240.0;
pub const PANEL_WIDTH_MAX: f32 = 440.0;
pub const PANEL_WIDTH_DEFAULT: f32 = 296.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoFormatPref {
    #[default]
    Any,
    /// Motion JPEG, usually the lowest CPU cost at high resolution.
    Mjpeg,
    Yuyv,
    /// Planar 4:2:0 NV12, common on Windows Media Foundation.
    Nv12,
}

impl VideoFormatPref {
    pub const ALL: [Self; 4] = [Self::Any, Self::Mjpeg, Self::Yuyv, Self::Nv12];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Any => "Auto",
            Self::Mjpeg => "MJPEG",
            Self::Yuyv => "YUYV",
            Self::Nv12 => "NV12",
        }
    }
}

/// Leaves remote control; every key is visible via egui 0.38 physical key events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseKey {
    #[default]
    F12,
    PrintScreen,
    ScrollLock,
    Escape,
    RightCtrl,
    Disabled,
}

impl ReleaseKey {
    pub const ALL: [Self; 6] = [
        Self::F12,
        Self::PrintScreen,
        Self::ScrollLock,
        Self::Escape,
        Self::RightCtrl,
        Self::Disabled,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::F12 => "F12",
            Self::PrintScreen => "Print Screen",
            Self::ScrollLock => "Scroll Lock",
            Self::Escape => "Esc",
            Self::RightCtrl => "Right Ctrl",
            Self::Disabled => "Disabled",
        }
    }

    pub const fn physical_key(self) -> Option<crate::keymap::PhysicalKey> {
        match self {
            Self::F12 => Some(crate::keymap::PhysicalKey::F12),
            Self::PrintScreen => Some(crate::keymap::PhysicalKey::PrintScreen),
            Self::ScrollLock => Some(crate::keymap::PhysicalKey::ScrollLock),
            Self::Escape => Some(crate::keymap::PhysicalKey::Escape),
            Self::RightCtrl => Some(crate::keymap::PhysicalKey::ControlRight),
            Self::Disabled => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    #[default]
    Dark,
    Light,
}

impl ThemePref {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Interface language; the first start is Chinese.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePref {
    #[default]
    Chinese,
    English,
}

impl LanguagePref {
    pub const ALL: [Self; 2] = [Self::Chinese, Self::English];

    /// Autonym, shown in its own language so the choice stays readable.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Chinese => "中文",
            Self::English => "English",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoPrefs {
    /// Matched first when reconnecting; falls back to `device_index`.
    pub device_name: Option<String>,
    pub device_index: Option<u32>,
    /// `0` asks for the highest mode the device offers.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: VideoFormatPref,
    pub display: DisplayMode,
    pub autoconnect: bool,
}

impl Default for VideoPrefs {
    fn default() -> Self {
        Self {
            device_name: None,
            device_index: None,
            width: 1920,
            height: 1080,
            fps: 30,
            format: VideoFormatPref::Any,
            display: DisplayMode::Fit,
            autoconnect: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlPrefs {
    pub release_key: ReleaseKey,
    pub start_control_on_connect: bool,
    pub release_on_focus_loss: bool,
    /// Ignore OS auto repeat so the target keeps its own repeat rate.
    pub ignore_auto_repeat: bool,
    /// Automatically synchronize target Caps Lock / Num Lock with this computer on entering control.
    pub sync_lock_keys_on_control: bool,
    pub mouse_mode: MouseModePref,
    pub relative_sensitivity: f32,
}

impl Default for ControlPrefs {
    fn default() -> Self {
        Self {
            release_key: ReleaseKey::F12,
            start_control_on_connect: true,
            release_on_focus_loss: true,
            ignore_auto_repeat: true,
            sync_lock_keys_on_control: false,
            mouse_mode: MouseModePref::Auto,
            relative_sensitivity: RELATIVE_SENSITIVITY_DEFAULT,
        }
    }
}

pub const AUDIO_VOLUME_DEFAULT: f32 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPrefs {
    /// Preferred capture audio device name; `None` auto-pairs with the active video device.
    pub device_name: Option<String>,
    /// Monitoring gain in `0.0..=1.0`; monitoring itself always starts muted on launch.
    pub volume: f32,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            device_name: None,
            volume: AUDIO_VOLUME_DEFAULT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotAction {
    /// Save directly into the configured folder without showing a save dialog.
    #[default]
    QuickSave,
    /// Copy the screenshot image directly to the system clipboard.
    CopyToClipboard,
    /// Open a Save As dialog every time.
    SaveAs,
}

impl ScreenshotAction {
    pub const ALL: [Self; 3] = [Self::QuickSave, Self::CopyToClipboard, Self::SaveAs];

    pub const fn label(self) -> &'static str {
        match self {
            Self::QuickSave => "Quick save (no dialog)",
            Self::CopyToClipboard => "Copy to clipboard",
            Self::SaveAs => "Save dialog",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingFormatPref {
    #[default]
    Auto,
    Mp4,
    Webm,
}

impl RecordingFormatPref {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Mp4, Self::Webm];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Mp4 => "MP4",
            Self::Webm => "WebM",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapturePrefs {
    /// Default action when clicking the toolbar screenshot button.
    pub screenshot_action: ScreenshotAction,
    /// Optional custom directory for quick-saved screenshots and recordings (`None` uses default).
    pub save_dir: Option<String>,
    /// Include capture-card audio when recording video.
    pub record_audio: bool,
    /// Preferred video recording container format (WebM/MP4 on Web; MP4 on desktop).
    pub recording_format: RecordingFormatPref,
}

impl Default for CapturePrefs {
    fn default() -> Self {
        Self {
            screenshot_action: ScreenshotAction::QuickSave,
            save_dir: None,
            record_audio: true,
            recording_format: RecordingFormatPref::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterfacePrefs {
    pub theme: ThemePref,
    pub language: LanguagePref,
    /// In logical points.
    pub panel_width: f32,
    pub show_panel: bool,
}

impl Default for InterfacePrefs {
    fn default() -> Self {
        Self {
            theme: ThemePref::Dark,
            language: LanguagePref::Chinese,
            panel_width: PANEL_WIDTH_DEFAULT,
            show_panel: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub schema_version: u32,
    #[serde(default)]
    pub video: VideoPrefs,
    #[serde(default)]
    pub audio: AudioPrefs,
    #[serde(default)]
    pub capture: CapturePrefs,
    #[serde(default)]
    pub control: ControlPrefs,
    #[serde(default)]
    pub interface: InterfacePrefs,
    #[serde(default = "default_presets")]
    pub presets: Vec<Preset>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            video: VideoPrefs::default(),
            audio: AudioPrefs::default(),
            capture: CapturePrefs::default(),
            control: ControlPrefs::default(),
            interface: InterfacePrefs::default(),
            presets: default_presets(),
        }
    }
}

impl Config {
    /// Validate every field; a loaded file is never silently repaired.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version > SCHEMA_VERSION {
            return Err(ConfigError::UnsupportedVersion {
                found: self.schema_version,
                supported: SCHEMA_VERSION,
            });
        }
        if self.schema_version == 0 {
            return Err(ConfigError::UnsupportedVersion {
                found: 0,
                supported: SCHEMA_VERSION,
            });
        }
        if self.presets.len() > MAX_PRESETS {
            return Err(ConfigError::Invalid(format!(
                "{} presets configured, the limit is {MAX_PRESETS}",
                self.presets.len()
            )));
        }
        for (index, preset) in self.presets.iter().enumerate() {
            preset
                .validate()
                .map_err(|error| ConfigError::Invalid(format!("preset {}: {error}", index + 1)))?;
        }
        if self.video.width > 16384 || self.video.height > 16384 || self.video.fps > 1000 {
            return Err(ConfigError::Invalid(
                "video mode is out of the supported range".to_string(),
            ));
        }
        if !(0.0..=1.0).contains(&self.audio.volume) {
            return Err(ConfigError::Invalid(
                "audio volume must be between 0.0 and 1.0".to_string(),
            ));
        }
        if self
            .capture
            .save_dir
            .as_deref()
            .is_some_and(|dir| dir.contains('\0'))
        {
            return Err(ConfigError::Invalid(
                "capture save directory contains an invalid NUL character".to_string(),
            ));
        }
        if !(PANEL_WIDTH_MIN..=PANEL_WIDTH_MAX).contains(&self.interface.panel_width) {
            return Err(ConfigError::Invalid(format!(
                "panel width must be between {PANEL_WIDTH_MIN:.0} and {PANEL_WIDTH_MAX:.0} points"
            )));
        }
        if !(RELATIVE_SENSITIVITY_MIN..=RELATIVE_SENSITIVITY_MAX)
            .contains(&self.control.relative_sensitivity)
        {
            return Err(ConfigError::Invalid(format!(
                "relative sensitivity must be between {RELATIVE_SENSITIVITY_MIN:.1} and \
                 {RELATIVE_SENSITIVITY_MAX:.1}"
            )));
        }
        Ok(())
    }

    /// Pretty JSON with a trailing newline.
    pub fn to_json(&self) -> Result<String, ConfigError> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn usable_presets(&self) -> impl Iterator<Item = (usize, &Preset)> {
        self.presets
            .iter()
            .enumerate()
            .filter(|(_, preset)| !preset.chord.is_empty())
    }
}

/// Notes and warnings produced by an import, shown in the import report dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("configuration JSON is invalid: {0}")]
    Json(String),
    #[error("configuration version {found} is newer than the supported version {supported}; please update the client")]
    UnsupportedVersion { found: u32, supported: u32 },
    #[error("{0}")]
    Invalid(String),
}

impl From<serde_json::Error> for ConfigError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.to_string())
    }
}

pub const CHORD_KEY_LIMIT: usize = MAX_CHORD_KEYS;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::modifier;
    use crate::shortcut::Chord;

    #[test]
    fn default_config_validates() {
        let config = Config::default();
        config.validate().expect("valid");
        assert_eq!(config.schema_version, SCHEMA_VERSION);
        assert_eq!(config.presets.len(), 10);
        assert_eq!(config.video.width, 1920);
        assert_eq!(config.control.mouse_mode, MouseModePref::Auto);
        assert_eq!(
            config.control.relative_sensitivity,
            RELATIVE_SENSITIVITY_DEFAULT
        );
    }

    #[test]
    fn the_interface_starts_in_chinese() {
        assert_eq!(Config::default().interface.language, LanguagePref::Chinese);
        assert_eq!(LanguagePref::default(), LanguagePref::Chinese);
        assert_eq!(LanguagePref::Chinese.label(), "中文");
        assert_eq!(LanguagePref::English.label(), "English");
    }

    #[test]
    fn the_language_is_persisted_and_required() {
        let mut config = Config::default();
        config.interface.language = LanguagePref::English;
        let text = config.to_json().expect("serialise");
        assert!(text.contains("\"language\": \"english\""));
        assert_eq!(
            Config::from_json(&text).expect("parse").interface.language,
            LanguagePref::English
        );

        let without_language = r#"{"schema_version":1,"interface":{"theme":"light","panel_width":296.0,"show_panel":true}}"#;
        assert!(matches!(
            Config::from_json(without_language),
            Err(ConfigError::Json(_))
        ));
    }

    #[test]
    fn mouse_preferences_survive_a_json_round_trip() {
        let mut config = Config::default();
        config.control.mouse_mode = MouseModePref::Relative;
        config.control.relative_sensitivity = 1.6;
        let text = config.to_json().expect("serialise");
        assert!(text.contains("\"mouse_mode\": \"relative\""));
        let parsed = Config::from_json(&text).expect("parse");
        assert_eq!(parsed.control.mouse_mode, MouseModePref::Relative);
        assert!((parsed.control.relative_sensitivity - 1.6).abs() < f32::EPSILON);
    }

    #[test]
    fn an_old_control_section_gets_the_new_mouse_defaults() {
        let text = r#"{"schema_version":1,"control":{"release_key":"escape"}}"#;
        let parsed = Config::from_json(text).expect("parse");
        assert_eq!(parsed.control.release_key, ReleaseKey::Escape);
        assert!(!parsed.control.sync_lock_keys_on_control);
        assert_eq!(parsed.control.mouse_mode, MouseModePref::Auto);
        assert_eq!(
            parsed.control.relative_sensitivity,
            RELATIVE_SENSITIVITY_DEFAULT
        );
    }

    #[test]
    fn relative_sensitivity_is_validated() {
        let mut config = Config::default();
        for value in [0.0, -1.0, 4.5, f32::NAN] {
            config.control.relative_sensitivity = value;
            assert!(
                matches!(config.validate(), Err(ConfigError::Invalid(_))),
                "value {value} was accepted"
            );
        }
        for value in [RELATIVE_SENSITIVITY_MIN, 1.0, RELATIVE_SENSITIVITY_MAX] {
            config.control.relative_sensitivity = value;
            assert!(config.validate().is_ok(), "value {value} was rejected");
        }
    }

    #[test]
    fn auto_mode_follows_the_firmware_protocol() {
        assert_eq!(MouseModePref::Auto.resolve(true), MouseMode::Relative);
        assert_eq!(MouseModePref::Auto.resolve(false), MouseMode::Absolute);
        assert_eq!(MouseModePref::Absolute.resolve(true), MouseMode::Absolute);
        assert_eq!(MouseModePref::Relative.resolve(false), MouseMode::Relative);
    }

    #[test]
    fn json_round_trip_preserves_every_field() {
        let mut config = Config::default();
        config.video.device_name = Some("USB Video".to_string());
        config.video.display = DisplayMode::Stretch;
        config.control.release_key = ReleaseKey::Escape;
        config.presets[0].name = "Del".to_string();
        let text = config.to_json().expect("serialise");
        assert!(text.ends_with('\n'));
        let parsed = Config::from_json(&text).expect("parse");
        assert_eq!(parsed, config);
    }

    #[test]
    fn newer_schema_is_rejected() {
        let config = Config {
            schema_version: SCHEMA_VERSION + 1,
            ..Config::default()
        };
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(
            Config::from_json(&text).map(|_| ()),
            Err(ConfigError::UnsupportedVersion {
                found: SCHEMA_VERSION + 1,
                supported: SCHEMA_VERSION,
            })
        );
    }

    #[test]
    fn missing_schema_version_is_rejected() {
        let text = r#"{"video":{}}"#;
        assert!(matches!(Config::from_json(text), Err(ConfigError::Json(_))));
    }

    #[test]
    fn corrupt_json_is_reported_not_replaced() {
        assert!(matches!(
            Config::from_json("{ not json "),
            Err(ConfigError::Json(_))
        ));
    }

    #[test]
    fn invalid_preset_fails_validation() {
        let mut config = Config::default();
        config.presets[0].name = String::new();
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn release_key_tables_are_consistent() {
        for key in ReleaseKey::ALL {
            let expected = key != ReleaseKey::Disabled;
            assert_eq!(key.physical_key().is_some(), expected);
        }
    }

    #[test]
    fn right_ctrl_is_offered_as_a_release_key() {
        assert_eq!(
            ReleaseKey::RightCtrl.physical_key(),
            Some(crate::keymap::PhysicalKey::ControlRight)
        );
        let config = Config {
            control: ControlPrefs {
                release_key: ReleaseKey::RightCtrl,
                ..ControlPrefs::default()
            },
            ..Config::default()
        };
        let text = config.to_json().unwrap();
        let parsed = Config::from_json(&text).unwrap();
        assert_eq!(parsed.control.release_key, ReleaseKey::RightCtrl);
        assert!(text.contains("\"right_ctrl\""));
    }

    #[test]
    fn chord_modifiers_survive_json_round_trip() {
        let mut config = Config::default();
        config.presets.push(Preset::new(
            "Shift+Ctrl+A",
            Chord::new(modifier::LEFT_CTRL | modifier::LEFT_SHIFT, [0x04]),
        ));
        let text = config.to_json().unwrap();
        let parsed = Config::from_json(&text).unwrap();
        assert_eq!(parsed.presets.last().unwrap().chord.label(), "Ctrl+Shift+A");
    }

    #[test]
    fn the_panel_width_range_is_one_definition() {
        let mut config = Config::default();
        config.interface.panel_width = PANEL_WIDTH_MIN;
        assert!(config.validate().is_ok());
        config.interface.panel_width = PANEL_WIDTH_MAX;
        assert!(config.validate().is_ok());
        config.interface.panel_width = PANEL_WIDTH_MIN - 0.5;
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
        config.interface.panel_width = PANEL_WIDTH_MAX + 0.5;
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn audio_prefs_default_for_legacy_configs_and_validate_volume() {
        let legacy = r#"{"schema_version":1}"#;
        let parsed = Config::from_json(legacy).expect("legacy config without audio");
        assert_eq!(parsed.audio, AudioPrefs::default());

        let mut config = Config::default();
        config.audio.volume = 0.0;
        assert!(config.validate().is_ok());
        config.audio.volume = 1.0;
        assert!(config.validate().is_ok());
        config.audio.volume = -0.1;
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
        config.audio.volume = 1.1;
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
        config.audio.volume = f32::NAN;
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn capture_prefs_default_for_legacy_configs_and_round_trip() {
        let legacy = r#"{"schema_version":1}"#;
        let parsed = Config::from_json(legacy).expect("legacy config without capture");
        assert_eq!(parsed.capture, CapturePrefs::default());
        assert_eq!(
            parsed.capture.screenshot_action,
            ScreenshotAction::QuickSave
        );
        assert!(parsed.capture.record_audio);
        assert_eq!(parsed.capture.recording_format, RecordingFormatPref::Auto);
        assert_eq!(parsed.capture.save_dir, None);

        let mut config = Config::default();
        config.capture.screenshot_action = ScreenshotAction::CopyToClipboard;
        config.capture.save_dir = Some(r"D:\Captures\KVM".to_string());
        config.capture.record_audio = false;
        config.capture.recording_format = RecordingFormatPref::Webm;
        let text = config.to_json().expect("serialise");
        let reloaded = Config::from_json(&text).expect("parse");
        assert_eq!(reloaded.capture, config.capture);

        config.capture.save_dir = Some("bad\0dir".to_string());
        assert!(matches!(config.validate(), Err(ConfigError::Invalid(_))));
    }
}
