//! Backend contract: the UI emits typed commands, the backend returns typed events.

use std::sync::Arc;

use egui::Key;
use kvm_core::config::{Config, MigrationReport, RecordingFormatPref, VideoFormatPref};
use kvm_core::{Payload, Reply, ReplyKind, SendPlan, UsbSwitchMode};

use crate::state::{AudioDevice, Tone, VideoDevice, VideoInfo, VideoMode};

/// Feature flags describing what the host platform shell supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    /// Can launch local OS helper applications (Notepad, Calculator, etc.).
    pub local_tools: bool,
    /// Supports programmatic window resizing (1:1 video fit and initial screen fit).
    pub window_resize: bool,
    /// Exposes UVC pixel format selection (MJPEG/YUYV/NV12).
    pub video_format_selection: bool,
    /// Requires a user gesture (device chooser) to authorize HID access.
    pub hid_user_gesture: bool,
    /// Supports locking system shortcuts while in fullscreen control (Web Keyboard Lock API).
    pub keyboard_lock_in_fullscreen: bool,
    /// Supports capture-card USB audio monitoring and toolbar mute toggle.
    pub audio_monitoring: bool,
    /// Can pick and persist a local save folder for quick screenshots and recordings.
    pub capture_directory: bool,
    /// Supports recording the capture video (and optional audio) stream to a file.
    pub video_recording: bool,
    /// Exposes container format preference (Auto / MP4 / WebM) for browser MediaRecorder.
    pub recording_format_selection: bool,
}

impl Default for PlatformCapabilities {
    fn default() -> Self {
        Self {
            local_tools: true,
            window_resize: true,
            video_format_selection: true,
            hid_user_gesture: false,
            keyboard_lock_in_fullscreen: false,
            audio_monitoring: true,
            capture_directory: true,
            video_recording: true,
            recording_format_selection: false,
        }
    }
}

/// Destination for a single-frame screenshot capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenshotTarget {
    /// Save directly into `save_dir` (or platform default / browser Downloads) without a dialog.
    QuickSave { save_dir: Option<String> },
    /// Copy the captured PNG/bitmap image straight to the system clipboard.
    CopyToClipboard,
    /// Open a Save As dialog (starting in `save_dir` when set).
    SaveAs { save_dir: Option<String> },
}

/// Successful screenshot result reported back to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenshotOutcome {
    Saved(String),
    Copied,
}

/// Final summary of a completed video recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingOutcome {
    pub path: String,
    pub duration_secs: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemTool {
    OnScreenKeyboard,
    Calculator,
    SnippingTool,
    Notepad,
}

impl SystemTool {
    pub const ALL: [Self; 4] = [
        Self::OnScreenKeyboard,
        Self::Calculator,
        Self::SnippingTool,
        Self::Notepad,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OnScreenKeyboard => "On-screen keyboard",
            Self::Calculator => "Calculator",
            Self::SnippingTool => "Snipping tool",
            Self::Notepad => "Notepad",
        }
    }
}

#[derive(Debug, Clone)]
pub enum PlatformCommand {
    /// Open the control interface silently (VID/PID/usage page are fixed by the firmware).
    ConnectHid,
    /// Open the control interface inside a user gesture (may show a browser WebHID chooser).
    ConnectHidInteractive,
    DisconnectHid,
    /// Send these reports, in order, without waiting for an acknowledgement.
    SendPayloads(Vec<Payload>),
    /// Force neutral keyboard/button release that bypasses a full queue; `position` = last pointer pos.
    SendRelease {
        position: Option<(u16, u16)>,
    },
    /// Run a single query; the backend must isolate stale replies and time out.
    Query(ReplyKind),
    /// Command 4; the device restarts and must be reopened.
    McuReset,
    /// Command 6 with a new mode, then re-query to confirm.
    UsbSwitch(UsbSwitchMode),
    RefreshVideoDevices,
    ListVideoModes {
        device_index: u32,
        device_name: String,
    },
    ConnectVideo {
        device: VideoDevice,
        mode: VideoMode,
        format: VideoFormatPref,
    },
    DisconnectVideo,
    /// Enumerate capture audio input devices.
    RefreshAudioDevices,
    /// Enable or disable capture audio monitoring, optionally choosing a device and gain (`0.0..=1.0`).
    SetAudioMonitor {
        enabled: bool,
        device_index: Option<u32>,
        volume: f32,
    },
    /// Play a timed sequence on the HID writer thread.
    RunPlan(Box<SendPlan>),
    /// Abandon the running plan and release keys.
    CancelPlan,
    /// Capture one video frame to clipboard, quick-save folder, or Save As dialog.
    Screenshot(ScreenshotTarget),
    /// Open a folder chooser to configure the quick-save / recording directory.
    PickCaptureDirectory,
    /// Open the active screenshot/recording folder in the host file manager.
    OpenCaptureDirectory {
        save_dir: Option<String>,
    },
    /// Start recording the active video stream (and optionally capture audio).
    StartRecording {
        save_dir: Option<String>,
        include_audio: bool,
        audio_device_index: Option<u32>,
        format: RecordingFormatPref,
    },
    /// Stop and finalize the active recording.
    StopRecording,
    /// Persist off the UI thread; must not overwrite a config file it could not read unless explicit.
    SaveConfig(Box<Config>),
    /// Like `SaveConfig`, but may replace an unreadable file and clears that protection.
    SaveConfigExplicit(Box<Config>),
    ImportJsonConfig,
    ExportJsonConfig(Box<Config>),
    ReadClipboard,
    OpenSystemTool(SystemTool),
    /// Hook or release the local keyboard so system shortcuts cannot escape while controlling.
    SetKeyboardCapture(bool),
    /// Enter or exit fullscreen via the platform shell (e.g. DOM Fullscreen API).
    SetFullscreen(bool),
    /// Lock or unlock the local pointer for relative mouse mode (e.g. DOM Pointer Lock API).
    SetCursorLock(bool),
    /// Release everything and stop the worker threads.
    Shutdown,
}

/// A key event captured by a platform keyboard hook before the local desktop sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedKey {
    /// Already resolved to the physical position the target should receive.
    pub key: Key,
    pub pressed: bool,
    pub repeat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Completed {
        sent: u32,
        total: u32,
    },
    Cancelled {
        sent: u32,
        total: u32,
    },
    Failed {
        sent: u32,
        total: u32,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum PlatformEvent {
    /// New device list; replaces the previous one.
    VideoDevices(Vec<VideoDevice>),
    /// Modes a device reported, largest first; `device_index` lets a stale list be ignored.
    VideoModes {
        device_index: u32,
        device_name: String,
        modes: Vec<VideoMode>,
    },
    /// Video link changed. `info` is only set when the device is ready.
    VideoChanged {
        state: kvm_core::LinkState,
        info: Option<VideoInfo>,
    },
    /// New audio input device list; replaces the previous one.
    AudioDevices(Vec<AudioDevice>),
    /// Audio monitoring state changed.
    AudioChanged {
        active: bool,
        device: Option<String>,
        error: Option<String>,
    },
    HidChanged(kvm_core::LinkState),
    Reply(Reply),
    /// A pending query timed out or was rejected.
    QueryFailed {
        kind: ReplyKind,
        message: String,
    },
    SendFailed(String),
    TaskProgress {
        sent: u32,
        total: u32,
    },
    TaskFinished(TaskOutcome),
    /// A configuration file was imported; the UI applies it and decides whether to keep it.
    ConfigImported {
        config: Box<Config>,
        report: Box<MigrationReport>,
    },
    ConfigImportFailed(String),
    ConfigSaved(Result<(), String>),
    Screenshot(Result<ScreenshotOutcome, String>),
    /// User chose a capture output directory from the native folder picker.
    CaptureDirectoryPicked(String),
    /// Screen recording started, stopped, or failed to start.
    RecordingChanged {
        active: bool,
        format: Option<String>,
        with_audio: bool,
        error: Option<String>,
    },
    /// Finalized recording output (or finalize failure).
    RecordingFinished(Result<RecordingOutcome, String>),
    Clipboard(Option<String>),
    /// Shell fullscreen state changed (e.g. DOM `fullscreenchange`).
    FullscreenChanged(bool),
    /// Shell pointer-lock state changed (e.g. DOM `pointerlockchange` or `pointerlockerror`).
    CursorLockChanged(bool),
    /// Free-form message, shown as a toast.
    Notice {
        tone: Tone,
        text: String,
    },
}

/// One RGB8 frame; `rgb` is ref-counted so the latest-frame slot and the screenshot share one buffer.
#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Arc<[u8]>,
    /// Monotonic counter so the UI can drop frames it has already shown.
    pub sequence: u64,
}

/// One GPU-resident frame already registered as an `egui::TextureId` (zero-copy WebGL2 video).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalVideoFrame {
    pub texture_id: egui::TextureId,
    pub width: u32,
    pub height: u32,
    /// Monotonic counter so the UI only counts newly decoded frames in FPS stats.
    pub sequence: u64,
}

/// A platform implementation: desktop today, WebHID/getUserMedia on Web.
pub trait PlatformBackend {
    /// Platform capabilities; defaults match the Windows desktop shell.
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::default()
    }
    /// Queue a command. Must not block the UI thread.
    fn send(&mut self, command: PlatformCommand);
    fn poll_events(&mut self) -> Vec<PlatformEvent>;
    /// Take the newest decoded CPU frame, replacing any older unconsumed one.
    fn take_frame(&mut self) -> Option<VideoFrame>;
    /// Take the newest GPU-resident external frame (zero-copy texture).
    fn take_external_frame(&mut self) -> Option<ExternalVideoFrame> {
        None
    }
    /// Keys the platform hook suppressed since the last call, in press order.
    fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
        Vec::new()
    }
    /// Current local host keyboard lock LEDs (Num/Caps/Scroll), if readable on this platform.
    fn host_lock_state(&self) -> Option<kvm_core::LedState> {
        None
    }
    /// Test hook: lets a harness inspect the fake backend after driving the UI.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }
}

/// Backend used by tests and by the `--no-device` smoke run.
#[derive(Debug, Default)]
pub struct NullBackend {
    pub capabilities: PlatformCapabilities,
    pub commands: Vec<PlatformCommand>,
    pub events: Vec<PlatformEvent>,
    pub frame: Option<VideoFrame>,
    pub external_frame: Option<ExternalVideoFrame>,
    pub captured: Vec<CapturedKey>,
    pub host_leds: Option<kvm_core::LedState>,
    /// Test hook: extra `take_frame` copies of `frame`, proving one repaint uploads one frame.
    pub repeat_frames: usize,
}

impl NullBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capabilities(capabilities: PlatformCapabilities) -> Self {
        Self {
            capabilities,
            ..Self::default()
        }
    }

    pub fn push(&mut self, event: PlatformEvent) {
        self.events.push(event);
    }
}

impl PlatformBackend for NullBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        self.capabilities
    }

    fn send(&mut self, command: PlatformCommand) {
        self.commands.push(command);
    }

    fn poll_events(&mut self) -> Vec<PlatformEvent> {
        std::mem::take(&mut self.events)
    }

    fn take_frame(&mut self) -> Option<VideoFrame> {
        if self.repeat_frames > 0 {
            self.repeat_frames -= 1;
            return self.frame.clone();
        }
        self.frame.take()
    }

    fn take_external_frame(&mut self) -> Option<ExternalVideoFrame> {
        self.external_frame.take()
    }

    fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
        std::mem::take(&mut self.captured)
    }

    fn host_lock_state(&self) -> Option<kvm_core::LedState> {
        self.host_leds
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}
