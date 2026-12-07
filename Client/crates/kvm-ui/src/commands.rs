//! Backend contract: the UI emits typed commands, the backend returns typed events.

use std::sync::Arc;

use egui::Key;
use kvm_core::config::{Config, MigrationReport, VideoFormatPref};
use kvm_core::{Payload, Reply, ReplyKind, SendPlan, UsbSwitchMode};

use crate::state::{Tone, VideoDevice, VideoInfo, VideoMode};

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
    /// Open the control interface (VID/PID/usage page are fixed by the firmware).
    ConnectHid,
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
    /// Play a timed sequence on the HID writer thread.
    RunPlan(Box<SendPlan>),
    /// Abandon the running plan and release keys.
    CancelPlan,
    Screenshot,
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
    Screenshot(Result<String, String>),
    Clipboard(Option<String>),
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

/// A platform implementation: desktop today, WebHID/getUserMedia later.
pub trait PlatformBackend {
    /// Queue a command. Must not block the UI thread.
    fn send(&mut self, command: PlatformCommand);
    fn poll_events(&mut self) -> Vec<PlatformEvent>;
    /// Take the newest decoded frame, replacing any older unconsumed one.
    fn take_frame(&mut self) -> Option<VideoFrame>;
    /// Keys the platform hook suppressed since the last call, in press order.
    fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
        Vec::new()
    }
    /// Test hook: lets a harness inspect the fake backend after driving the UI.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }
}

/// Backend used by tests and by the `--no-device` smoke run.
#[derive(Debug, Default)]
pub struct NullBackend {
    pub commands: Vec<PlatformCommand>,
    pub events: Vec<PlatformEvent>,
    pub frame: Option<VideoFrame>,
    pub captured: Vec<CapturedKey>,
    /// Test hook: extra `take_frame` copies of `frame`, proving one repaint uploads one frame.
    pub repeat_frames: usize,
}

impl NullBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: PlatformEvent) {
        self.events.push(event);
    }
}

impl PlatformBackend for NullBackend {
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

    fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
        std::mem::take(&mut self.captured)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}
