//! Shared `egui` interface for the USB KVM Card client; platform I/O via [`commands::PlatformBackend`].

pub mod app;
pub mod commands;
pub mod dialogs;
pub mod i18n;
pub mod input;
pub mod state;
pub mod theme;
pub mod views;
pub mod widgets;

pub use app::KvmApp;
pub use commands::{
    CapturedKey, ExternalVideoFrame, NullBackend, PlatformBackend, PlatformCapabilities,
    PlatformCommand, PlatformEvent, RecordingOutcome, ScreenshotOutcome, ScreenshotTarget,
    SystemTool, TaskOutcome, VideoFrame,
};
pub use i18n::Lang;
pub use state::{
    AudioDevice, AudioState, ControlPhase, FrameStats, PauseReason, RecordingState, TaskState,
    Tone, UsbState, VideoDevice, VideoInfo, VideoMode,
};

/// Product name shown in the window title and the interface.
pub const APP_NAME: &str = "USB KVM Card";
