//! UI state types driven by `egui`'s monotonic frame clock (`input.time`), not `Instant::now`.

use kvm_core::{LinkState, UsbSwitchMode, UsbSwitchStatus};

use crate::i18n::Lang;

pub const TOAST_LIFETIME: f64 = 4.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub const fn for_link(state: &LinkState) -> Self {
        match state {
            LinkState::Disconnected => Self::Neutral,
            LinkState::Connecting => Self::Accent,
            LinkState::Ready => Self::Success,
            LinkState::Failed(_) => Self::Danger,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoDevice {
    /// Enumeration order index, used to reopen the device.
    pub index: u32,
    pub name: String,
}

impl VideoDevice {
    pub fn new(index: u32, name: impl Into<String>) -> Self {
        Self {
            index,
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    /// Enumeration order index, used to select the audio input device.
    pub index: u32,
    pub name: String,
}

impl AudioDevice {
    pub fn new(index: u32, name: impl Into<String>) -> Self {
        Self {
            index,
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioState {
    pub active: bool,
    pub device: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecordingState {
    pub active: bool,
    pub pending: bool,
    pub started_at: Option<f64>,
    pub format: Option<String>,
    pub with_audio: bool,
    pub last_saved: Option<String>,
}

impl RecordingState {
    pub fn elapsed_secs(&self, now: f64) -> u64 {
        match (self.active, self.started_at) {
            (true, Some(start)) if now >= start => (now - start).floor() as u64,
            _ => 0,
        }
    }

    pub fn format_duration(secs: u64) -> String {
        let hours = secs / 3600;
        let minutes = (secs % 3600) / 60;
        let seconds = secs % 60;
        if hours > 0 {
            format!("{hours:02}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes:02}:{seconds:02}")
        }
    }

    pub fn format_bytes(bytes: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = 1024.0 * 1024.0;
        const GB: f64 = 1024.0 * 1024.0 * 1024.0;
        let size = bytes as f64;
        if size >= GB {
            format!("{:.2} GB", size / GB)
        } else if size >= MB {
            format!("{:.1} MB", size / MB)
        } else if size >= KB {
            format!("{:.0} KB", size / KB)
        } else {
            format!("{bytes} B")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl VideoMode {
    pub const fn new(width: u32, height: u32, fps: u32) -> Self {
        Self { width, height, fps }
    }

    pub fn resolution_label(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    pub fn full_label(&self) -> String {
        if self.fps > 0 {
            format!("{}x{} @ {}fps", self.width, self.height, self.fps)
        } else {
            self.resolution_label()
        }
    }
}

/// What the video link actually does, as opposed to what was requested.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub device: String,
    /// Mode the backend reported after opening the device.
    pub actual: VideoMode,
    /// Pixel format reported by the backend, for example `MJPEG`.
    pub format: String,
}

/// A short lived notification shown at the bottom of the window.
#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub tone: Tone,
    /// Interface time (seconds) this toast was created at.
    pub created: f64,
}

impl Toast {
    pub fn new(tone: Tone, text: impl Into<String>, now: f64) -> Self {
        Self {
            text: text.into(),
            tone,
            created: now,
        }
    }

    pub fn is_expired(&self, now: f64) -> bool {
        now - self.created > TOAST_LIFETIME
    }
}

/// Why remote control is not live even though a device is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    /// A simulated typing or chord task owns the keyboard.
    Task,
    LocalInput,
    FocusLost,
    /// No video device, so the pointer has no target rectangle.
    NoVideo,
    DeviceError,
}

impl PauseReason {
    pub fn label(self, l: Lang) -> &'static str {
        l.t(match self {
            Self::Task => "sending input task",
            Self::LocalInput => "local input",
            Self::FocusLost => "window unfocused",
            Self::NoVideo => "no video",
            Self::DeviceError => "device error",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlPhase {
    Off,
    /// Keyboard and mouse are forwarded to the target.
    Live,
    Paused(PauseReason),
}

impl ControlPhase {
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    pub fn label(self, l: Lang) -> String {
        match self {
            Self::Off => l.t("Not controlling").to_string(),
            Self::Live => l.t("Controlling").to_string(),
            Self::Paused(reason) => l.paused(reason.label(l)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskState {
    pub label: String,
    pub running: bool,
    /// Long tasks show progress and pause control; a one-shot chord stays invisible.
    pub show_progress: bool,
    /// Silent background tasks (such as lock-key sync) do not emit completion toasts.
    pub silent: bool,
    pub sent: u32,
    pub total: u32,
    pub last_message: Option<String>,
}

impl TaskState {
    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.sent as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }

    pub fn shows_progress(&self) -> bool {
        self.running && self.show_progress
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsbState {
    /// Latest telemetry reported by the firmware; `None` until the first reply arrives.
    pub status: Option<UsbSwitchStatus>,
    pub busy: bool,
    pub error: Option<String>,
}

impl UsbState {
    pub fn mode(&self) -> Option<UsbSwitchMode> {
        self.status.map(|status| status.mode())
    }

    pub fn slave_vbus_present(&self) -> Option<bool> {
        self.status.map(|status| status.slave_vbus_present)
    }

    pub fn can_select_target(&self) -> bool {
        self.slave_vbus_present() != Some(false)
    }

    pub fn in_cooldown(&self) -> bool {
        self.status.is_some_and(|status| status.cooldown)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub width: u32,
    pub height: u32,
    /// Frames decoded since the video connection was established.
    pub frames: u64,
    /// Frames per second, refreshed once per second.
    pub fps: f32,
}

/// Small rolling FPS meter fed by the interface clock, so tests advance time instead of sleeping.
#[derive(Debug, Clone, Default)]
pub struct FpsMeter {
    /// Interface time of the current window; `None` after reset so the first frame opens it.
    window_start: Option<f64>,
    window_count: u32,
    fps: f32,
}

impl FpsMeter {
    pub fn reset(&mut self) {
        self.window_start = None;
        self.window_count = 0;
        self.fps = 0.0;
    }

    pub fn tick(&mut self, now: f64) -> f32 {
        let start = *self.window_start.get_or_insert(now);
        self.window_count += 1;
        let elapsed = now - start;
        if elapsed >= 0.5 {
            self.fps = self.window_count as f32 / elapsed as f32;
            self.window_start = Some(now);
            self.window_count = 0;
        }
        self.fps
    }

    pub fn fps(&self) -> f32 {
        self.fps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_tone_mapping_is_explicit() {
        assert_eq!(Tone::for_link(&LinkState::Disconnected), Tone::Neutral);
        assert_eq!(Tone::for_link(&LinkState::Connecting), Tone::Accent);
        assert_eq!(Tone::for_link(&LinkState::Ready), Tone::Success);
        assert_eq!(
            Tone::for_link(&LinkState::Failed("boom".into())),
            Tone::Danger
        );
    }

    #[test]
    fn control_labels_are_human_readable() {
        assert_eq!(ControlPhase::Off.label(Lang::ENGLISH), "Not controlling");
        assert_eq!(ControlPhase::Live.label(Lang::ENGLISH), "Controlling");
        assert_eq!(
            ControlPhase::Paused(PauseReason::FocusLost).label(Lang::ENGLISH),
            "Paused · window unfocused"
        );
        assert_eq!(ControlPhase::Off.label(Lang::CHINESE), "未在控制");
        assert_eq!(
            ControlPhase::Paused(PauseReason::FocusLost).label(Lang::CHINESE),
            "已暂停 · 窗口未聚焦"
        );
    }

    #[test]
    fn mode_labels_include_the_frame_rate_only_when_known() {
        assert_eq!(
            VideoMode::new(1920, 1080, 30).full_label(),
            "1920x1080 @ 30fps"
        );
        assert_eq!(VideoMode::new(1920, 1080, 0).full_label(), "1920x1080");
    }

    #[test]
    fn task_progress_handles_the_empty_case() {
        let mut task = TaskState::default();
        assert_eq!(task.progress(), 0.0);
        task.sent = 5;
        task.total = 10;
        assert!((task.progress() - 0.5).abs() < f32::EPSILON);
        task.sent = 20;
        assert_eq!(task.progress(), 1.0);
    }

    #[test]
    fn only_running_tasks_with_progress_are_visible() {
        let mut task = TaskState::default();
        assert!(!task.shows_progress());
        task.running = true;
        assert!(!task.shows_progress());
        task.show_progress = true;
        assert!(task.shows_progress());
        task.running = false;
        assert!(!task.shows_progress());
    }

    #[test]
    fn toasts_expire_on_the_interface_clock() {
        // Interface clock, not `Instant::now`: no sleeping and it runs in a browser.
        let toast = Toast::new(Tone::Success, "hello", 10.0);
        assert!(!toast.is_expired(10.0));
        assert!(!toast.is_expired(10.0 + TOAST_LIFETIME - 0.1));
        assert!(toast.is_expired(10.0 + TOAST_LIFETIME + 0.1));
    }

    #[test]
    fn the_fps_meter_needs_a_measurement_window() {
        let mut meter = FpsMeter::default();
        // The first frame only opens the window; an arbitrary-origin rate would be meaningless.
        assert_eq!(meter.tick(100.0), 0.0);
        for _ in 0..29 {
            meter.tick(100.0);
        }
        // 31 frames inside the 0.5 s window.
        let fps = meter.tick(100.5);
        assert!((fps - 62.0).abs() < 1.0, "fps={fps}");
        meter.reset();
        assert_eq!(meter.fps(), 0.0);
    }
}
