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
    CapturedKey, NullBackend, PlatformBackend, PlatformCommand, PlatformEvent, SystemTool,
    TaskOutcome, VideoFrame,
};
pub use i18n::Lang;
pub use state::{
    ControlPhase, FrameStats, PauseReason, TaskState, Tone, UsbState, VideoDevice, VideoInfo,
    VideoMode,
};

/// Product name shown in the window title and the interface.
pub const APP_NAME: &str = "USB KVM Card";
