//! Shared core: protocol, key model, input state machines, geometry, plans; no UI/HID/OS deps.

pub mod config;
pub mod geometry;
pub mod keyboard;
pub mod keymap;
pub mod mouse;
pub mod plan;
pub mod protocol;
pub mod shortcut;
pub mod text;

pub use config::{Config, MouseModePref};
pub use geometry::{content_rect, remote_position, DisplayMode, Rect};
pub use keyboard::{KeyOutcome, KeyboardState, KEY_SLOT_COUNT};
pub use keymap::PhysicalKey;
pub use mouse::{
    MouseButton, MouseMode, MouseState, PointerPosition, RelativeAccumulator, WheelAccumulator,
};
pub use plan::{PlanKind, PlanPlayer, SendPlan, TextPlanError};
pub use protocol::{
    HidProtocol, MouseConfigFlags, MouseConfigStatus, MouseTopology, Payload, Reply, ReplyError,
    ReplyKind, UsbSwitchBoard2Status, UsbSwitchError, UsbSwitchMode, UsbSwitchPhase,
    UsbSwitchStatus,
};
pub use shortcut::{Chord, Preset};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LinkState {
    #[default]
    Disconnected,
    Connecting,
    Ready,
    /// User-facing message carries the failure reason category.
    Failed(String),
}

impl LinkState {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Connecting)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(message) => Some(message),
            _ => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::Ready => "Ready",
            Self::Failed(message) => message,
        }
    }
}
