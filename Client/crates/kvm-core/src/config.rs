//! Versioned JSON config plus read-only legacy YAML import; unknown newer schemas are rejected.

use serde::{Deserialize, Serialize};

use crate::geometry::DisplayMode;
use crate::mouse::MouseMode;
#[cfg(feature = "legacy-yaml")]
use crate::shortcut::Chord;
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
            mouse_mode: MouseModePref::Auto,
            relative_sensitivity: RELATIVE_SENSITIVITY_DEFAULT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfacePrefs {
    pub theme: ThemePref,
    /// In logical points.
    pub panel_width: f32,
    pub show_panel: bool,
}

impl Default for InterfacePrefs {
    fn default() -> Self {
        Self {
            theme: ThemePref::Dark,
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

/// Shared by the JSON import/export report, so it is not feature gated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

impl MigrationReport {
    #[cfg(feature = "legacy-yaml")]
    fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    #[cfg(feature = "legacy-yaml")]
    fn warn(&mut self, text: impl Into<String>) {
        self.warnings.push(text.into());
    }

    #[cfg(feature = "legacy-yaml")]
    pub fn imported_presets(&self, count: usize) -> String {
        format!("Imported {count} shortcut preset(s)")
    }
}

#[cfg(feature = "legacy-yaml")]
#[derive(Debug, Clone)]
pub struct ImportedConfig {
    pub config: Config,
    pub report: MigrationReport,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("configuration JSON is invalid: {0}")]
    Json(String),
    #[cfg(feature = "legacy-yaml")]
    #[error("configuration YAML is invalid: {0}")]
    Yaml(String),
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

#[cfg(feature = "legacy-yaml")]
impl From<serde_yaml::Error> for ConfigError {
    fn from(error: serde_yaml::Error) -> Self {
        Self::Yaml(error.to_string())
    }
}

#[cfg(feature = "legacy-yaml")]
#[derive(Debug, Deserialize)]
struct LegacyConfig {
    #[serde(default)]
    camera_config: Option<LegacyCamera>,
    #[serde(default)]
    config: Option<LegacyMisc>,
    #[serde(default)]
    shortcut_key: Option<LegacyShortcuts>,
}

#[cfg(feature = "legacy-yaml")]
#[derive(Debug, Deserialize)]
struct LegacyCamera {
    #[serde(default, rename = "device_No")]
    device_no: Option<u32>,
    #[serde(default, rename = "device_name")]
    device_name: Vec<String>,
    #[serde(default, rename = "resolution_X")]
    resolution_x: Option<u32>,
    #[serde(default, rename = "resolution_Y")]
    resolution_y: Option<u32>,
    #[serde(default, rename = "startup_autoConnect")]
    startup_autoconnect: Option<bool>,
}

#[cfg(feature = "legacy-yaml")]
#[derive(Debug, Deserialize)]
struct LegacyMisc {
    #[serde(default)]
    hide_mouse: Option<bool>,
    #[serde(default)]
    mouse_jump_frame_count: Option<u32>,
}

#[cfg(feature = "legacy-yaml")]
#[derive(Debug, Deserialize)]
struct LegacyShortcuts {
    #[serde(default)]
    shortcut_key_hidcode: Vec<Vec<u8>>,
    #[serde(default)]
    shortcut_key_name: Vec<String>,
}

/// Legacy camera index and mouse heuristics are not portable, so they are reported, not guessed.
#[cfg(feature = "legacy-yaml")]
pub fn import_legacy_yaml(text: &str) -> Result<ImportedConfig, ConfigError> {
    let legacy: LegacyConfig = serde_yaml::from_str(text)?;
    let mut report = MigrationReport::default();
    let mut config = Config::default();
    // An imported list replaces the presets, but only if it is non-empty.
    let mut imported_presets: Vec<Preset> = Vec::new();

    if let Some(camera) = legacy.camera_config {
        let mut matched_name = None;
        if let Some(index) = camera.device_no {
            matched_name = camera
                .device_name
                .get(index as usize)
                .cloned()
                .filter(|name| !name.trim().is_empty());
            if matched_name.is_some() {
                report.note(format!(
                    "Camera preference recorded as device #{index} in the old file; device indexes are not stable, please confirm the device."
                ));
            } else {
                report.warn(format!(
                    "Old file referenced camera #{index}, which is not in its own device list; please select the device again."
                ));
            }
        }
        config.video.device_name = matched_name;
        config.video.device_index = camera.device_no;
        if let (Some(width), Some(height)) = (camera.resolution_x, camera.resolution_y) {
            if width > 0 && height > 0 {
                config.video.width = width;
                config.video.height = height;
                report.note(format!("Requested video mode {width}x{height} imported."));
            }
        }
        if let Some(autoconnect) = camera.startup_autoconnect {
            config.video.autoconnect = autoconnect;
        }
        report.note("Display mode reset to 'Fit'; the old client stretched the picture.");
    }

    if let Some(misc) = legacy.config {
        if misc.hide_mouse.is_some() {
            report.note("'hide_mouse' was not part of any working feature and is not imported.");
        }
        if misc.mouse_jump_frame_count.is_some() {
            report.warn(
                "'mouse_jump_frame_count' belonged to an unused workaround and is not imported.",
            );
        }
    }

    if let Some(shortcuts) = legacy.shortcut_key {
        let count = shortcuts
            .shortcut_key_hidcode
            .len()
            .max(shortcuts.shortcut_key_name.len());
        for index in 0..count {
            let name = shortcuts
                .shortcut_key_name
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("Preset {}", index + 1));
            let Some(report_bytes) = shortcuts.shortcut_key_hidcode.get(index) else {
                report.warn(format!(
                    "Shortcut '{name}' has a name but no key data; skipped."
                ));
                continue;
            };
            match Chord::from_legacy_report(report_bytes) {
                Ok(chord) => {
                    let mut preset = Preset::new(name, chord);
                    preset.name = preset.name.trim().to_string();
                    if preset.validate().is_ok() {
                        imported_presets.push(preset);
                    } else {
                        report.warn(format!(
                            "Shortcut '{}' was invalid and skipped.",
                            preset.name
                        ));
                    }
                }
                Err(error) => report.warn(format!(
                    "Shortcut '{name}' could not be decoded ({error}); skipped."
                )),
            }
        }
        if imported_presets.len() > MAX_PRESETS {
            report.warn(format!(
                "Only the first {MAX_PRESETS} shortcuts were imported."
            ));
            imported_presets.truncate(MAX_PRESETS);
        }
        if !imported_presets.is_empty() {
            let count = imported_presets.len();
            config.presets = imported_presets;
            report.note(report.imported_presets(count));
        } else {
            report.warn("No shortcut could be imported; the built-in defaults are kept.");
        }
    } else {
        report.note("No shortcut section in the old file; the built-in defaults are kept.");
    }

    config.validate()?;
    Ok(ImportedConfig { config, report })
}

pub const CHORD_KEY_LIMIT: usize = MAX_CHORD_KEYS;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::modifier;
    use crate::shortcut::Chord;

    #[cfg(feature = "legacy-yaml")]
    const LEGACY: &str = r#"
camera_config:
  connected: false
  device_No: 0
  device_name:
  - USB Video
  - OBS Virtual Camera
  resolution_X: 1360
  resolution_Y: 768
  startup_autoConnect: false
config:
  hide_mouse: true
  mouse_jump_frame_count: 20
shortcut_key:
  shortcut_key_hidcode:
  - [1, 0, 5, 0, 76, 0]
  - [1, 0, 4, 0, 43, 0]
  shortcut_key_name:
  - Ctrl+Alt+Del
  - Alt+Tab
"#;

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

    #[cfg(feature = "legacy-yaml")]
    #[test]
    fn legacy_yaml_import_converts_camera_and_shortcuts() {
        let imported = import_legacy_yaml(LEGACY).expect("import");
        assert_eq!(imported.config.video.width, 1360);
        assert_eq!(imported.config.video.height, 768);
        assert_eq!(
            imported.config.video.device_name.as_deref(),
            Some("USB Video")
        );
        assert!(!imported.config.video.autoconnect);
        assert_eq!(imported.config.presets.len(), 2);
        assert_eq!(imported.config.presets[0].name, "Ctrl+Alt+Del");
        assert_eq!(
            imported.config.presets[0].chord.payload().to_string(),
            "01 00 05 00 4C 00 00 00 00 00"
        );
        assert!(!imported.report.notes.is_empty());
        assert!(!imported.report.warnings.is_empty());
    }

    #[cfg(feature = "legacy-yaml")]
    #[test]
    fn legacy_import_keeps_defaults_when_shortcuts_are_missing() {
        let imported =
            import_legacy_yaml("camera_config:\n  resolution_X: 1280\n").expect("import");
        assert_eq!(imported.config.presets.len(), 10);
        assert_eq!(imported.config.video.height, 1080);
        assert!(imported
            .report
            .notes
            .iter()
            .any(|note| note.contains("built-in defaults")));
    }

    #[cfg(feature = "legacy-yaml")]
    #[test]
    fn legacy_import_reports_broken_shortcuts_without_failing() {
        let yaml = r#"
shortcut_key:
  shortcut_key_hidcode:
  - [2, 0, 0, 0, 0, 0]
  - [1, 0, 1, 0, 4, 0]
  shortcut_key_name:
  - Broken
  - Good
"#;
        let imported = import_legacy_yaml(yaml).expect("import");
        assert_eq!(imported.config.presets.len(), 1);
        assert_eq!(imported.config.presets[0].name, "Good");
        assert!(imported
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("Broken")));
    }

    #[cfg(feature = "legacy-yaml")]
    #[test]
    fn legacy_import_of_empty_document_yields_defaults() {
        let imported = import_legacy_yaml("").expect("import");
        assert_eq!(imported.config, Config::default());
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
}
