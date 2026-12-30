//! Frozen 10-byte wire protocol; values mirror `Firmware/src` (`kvm.c`, `usb_descriptors.c`).

pub const VENDOR_ID: u16 = 0x413D;
pub const CONTROLLER_PRODUCT_ID: u16 = 0x2107;
/// Target-side interface; the desktop client must never open it.
pub const CONTROLLED_PRODUCT_ID: u16 = 0x2108;
pub const CONTROL_USAGE_PAGE: u16 = 0xFF00;
pub const PAYLOAD_LEN: usize = 10;
/// Largest coordinate the firmware accepts (`0..=32767`).
pub const COORD_MAX: u16 = 32767;

/// Command bytes, not HID report ids.
pub mod command {
    pub const KEYBOARD: u8 = 1;
    pub const MOUSE: u8 = 2;
    pub const LED_STATE: u8 = 3;
    /// The device disconnects and must be reopened afterwards.
    pub const MCU_RESET: u8 = 4;
    /// WS2812B pixel colour; the client never exposes it.
    pub const RGB: u8 = 5;
    pub const USB_SWITCH: u8 = 6;
    pub const MOUSE_REL: u8 = 7;
    pub const MOUSE_CONFIG: u8 = 8;
}

pub mod mouse_config {
    pub const QUERY: u8 = 0x00;
    pub const SET: u8 = 0x01;
    pub const STATUS: u8 = 0x80;
}

pub mod modifier {
    pub const LEFT_CTRL: u8 = 0x01;
    pub const LEFT_SHIFT: u8 = 0x02;
    pub const LEFT_ALT: u8 = 0x04;
    pub const LEFT_GUI: u8 = 0x08;
    pub const RIGHT_CTRL: u8 = 0x10;
    pub const RIGHT_SHIFT: u8 = 0x20;
    pub const RIGHT_ALT: u8 = 0x40;
    pub const RIGHT_GUI: u8 = 0x80;
    pub const ALL: u8 = 0xFF;
}

pub mod button {
    pub const LEFT: u8 = 0x01;
    pub const RIGHT: u8 = 0x02;
    pub const MIDDLE: u8 = 0x04;
    pub const BACK: u8 = 0x08;
    pub const FORWARD: u8 = 0x10;
    pub const SUPPORTED: u8 = LEFT | RIGHT | MIDDLE | BACK | FORWARD;
}

/// HID relative minimum; -128 is the null value.
pub const RELATIVE_MIN: i16 = -127;
pub const RELATIVE_MAX: i16 = 127;

/// A normalised 10-byte command payload with no platform-specific prefix.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Payload([u8; PAYLOAD_LEN]);

impl Payload {
    pub const fn from_array(bytes: [u8; PAYLOAD_LEN]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; PAYLOAD_LEN] {
        &self.0
    }

    pub const fn command(&self) -> u8 {
        self.0[0]
    }

    pub const fn byte(&self, index: usize) -> u8 {
        self.0[index]
    }

    /// hidapi write buffer: leading report-id placeholder, then the ten bytes.
    pub fn for_hidapi_write(&self) -> [u8; PAYLOAD_LEN + 1] {
        let mut buffer = [0u8; PAYLOAD_LEN + 1];
        buffer[1..].copy_from_slice(&self.0);
        buffer
    }

    /// Plain pointer move; consecutive ones merge because only the last position matters.
    pub fn is_mouse_move(&self) -> bool {
        self.0[0] == command::MOUSE && self.0[2] == 0 && self.0[7] == 0
    }

    pub fn is_relative_mouse_move(&self) -> bool {
        self.0[0] == command::MOUSE_REL && self.0[2] == 0 && self.0[5] == 0 && self.0[6] == 0
    }
}

impl core::fmt::Debug for Payload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Payload(")?;
        for (index, byte) in self.0.iter().enumerate() {
            if index > 0 {
                write!(f, " ")?;
            }
            write!(f, "{byte:02X}")?;
        }
        write!(f, ")")
    }
}

impl core::fmt::Display for Payload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            if index > 0 {
                write!(f, " ")?;
            }
            write!(f, "{byte:02X}")?;
        }
        Ok(())
    }
}

/// Controlled-port USB interface layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseTopology {
    Dual,
    BootOnly,
    AbsOnly,
}

impl MouseTopology {
    pub const ALL: [Self; 3] = [Self::Dual, Self::BootOnly, Self::AbsOnly];

    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Dual => 0,
            Self::BootOnly => 1,
            Self::AbsOnly => 2,
        }
    }

    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Dual),
            1 => Some(Self::BootOnly),
            2 => Some(Self::AbsOnly),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dual => "Dual (relative + absolute)",
            Self::BootOnly => "Boot mouse only",
            Self::AbsOnly => "Absolute mouse only",
        }
    }
}

/// Protocol selected by `SET_PROTOCOL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidProtocol {
    Boot,
    Report,
}

impl HidProtocol {
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Boot),
            1 => Some(Self::Report),
            _ => None,
        }
    }

    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Boot => 0,
            Self::Report => 1,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Boot => "Boot",
            Self::Report => "Report",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseConfigFlags {
    raw: u8,
}

impl MouseConfigFlags {
    pub const STRICT_3BYTE: u8 = 1 << 0;
    pub const PERSIST: u8 = 1 << 1;

    pub const fn from_raw(raw: u8) -> Self {
        Self { raw }
    }

    pub const fn raw(self) -> u8 {
        self.raw
    }

    pub const fn strict_3byte(self) -> bool {
        self.raw & Self::STRICT_3BYTE != 0
    }

    pub const fn persisted(self) -> bool {
        self.raw & Self::PERSIST != 0
    }

    pub const fn with_strict_3byte(self, enabled: bool) -> Self {
        let raw = if enabled {
            self.raw | Self::STRICT_3BYTE
        } else {
            self.raw & !Self::STRICT_3BYTE
        };
        Self { raw }
    }

    pub const fn with_persist(self, enabled: bool) -> Self {
        let raw = if enabled {
            self.raw | Self::PERSIST
        } else {
            self.raw & !Self::PERSIST
        };
        Self { raw }
    }

    pub const fn for_set(strict_3byte: bool, persist: bool) -> Self {
        let mut raw = 0;
        if strict_3byte {
            raw |= Self::STRICT_3BYTE;
        }
        if persist {
            raw |= Self::PERSIST;
        }
        Self { raw }
    }
}

/// `CMD_MOUSE_CFG` reply: controlled topology and protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseConfigStatus {
    pub topology: MouseTopology,
    pub flags: MouseConfigFlags,
    pub mouse_protocol: HidProtocol,
    pub keyboard_protocol: HidProtocol,
    pub configured: bool,
}

impl MouseConfigStatus {
    pub const fn relative_active(self) -> bool {
        match self.topology {
            MouseTopology::AbsOnly => false,
            MouseTopology::BootOnly => true,
            MouseTopology::Dual => matches!(self.mouse_protocol, HidProtocol::Boot),
        }
    }

    pub const fn supports_relative(self) -> bool {
        !matches!(self.topology, MouseTopology::AbsOnly)
    }

    pub const fn supports_absolute(self) -> bool {
        !matches!(self.topology, MouseTopology::BootOnly)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LedState {
    raw: u8,
}

impl LedState {
    pub const fn from_raw(raw: u8) -> Self {
        Self { raw: raw & 0b111 }
    }

    pub const fn raw(self) -> u8 {
        self.raw
    }

    pub const fn num_lock(self) -> bool {
        self.raw & 0b001 != 0
    }

    pub const fn caps_lock(self) -> bool {
        self.raw & 0b010 != 0
    }

    pub const fn scroll_lock(self) -> bool {
        self.raw & 0b100 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbSwitchMode {
    /// Detached; the firmware calls this `float`.
    Disconnected,
    Controller,
    Controlled,
}

impl UsbSwitchMode {
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Disconnected => 0,
            Self::Controller => 1,
            Self::Controlled => 2,
        }
    }

    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Disconnected),
            1 => Some(Self::Controller),
            2 => Some(Self::Controlled),
            _ => None,
        }
    }

    pub const fn query_byte() -> u8 {
        3
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Controller => "Controller",
            Self::Controlled => "Controlled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbSwitchPhase {
    Idle,
    BootWait,
    DisconnectingData,
    PowerOffDischarge,
    PowerOnStabilize,
    Cooldown,
    Unknown(u8),
}

impl UsbSwitchPhase {
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Idle,
            1 => Self::BootWait,
            2 => Self::DisconnectingData,
            3 => Self::PowerOffDischarge,
            5 => Self::PowerOnStabilize,
            7 => Self::Cooldown,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbSwitchError {
    None,
    NoSlaveVbus,
    Busy,
    SlaveVbusLost,
    InvalidArg,
    Unknown(u8),
}

impl UsbSwitchError {
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::None,
            1 => Self::NoSlaveVbus,
            2 => Self::Busy,
            3 => Self::SlaveVbusLost,
            4 => Self::InvalidArg,
            other => Self::Unknown(other),
        }
    }
}

/// Extended PER USB switch telemetry reported by Board2 (`hw_rev >= 2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbSwitchBoard2Status {
    pub master_power: bool,
    pub slave_power: bool,
    pub slave_vbus_present: bool,
    pub busy: bool,
    pub cooldown: bool,
    pub target_mode: UsbSwitchMode,
    pub phase: UsbSwitchPhase,
    pub last_error: UsbSwitchError,
    pub event_seq: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbSwitchStatus {
    pub power: bool,
    /// Selection line (`IN` on Board1, `S`/`PA14` on Board2).
    pub select: bool,
    /// Enable line, active low (`EN#` on Board1, `OE#`/`PA15` on Board2).
    pub enable: bool,
    /// False when this board has no switch fitted.
    pub supported: bool,
    /// Hardware revision (`0` = unsupported, `1` = Board1, `2` = Board2).
    pub hw_rev: u8,
    /// Extended telemetry populated only when `hw_rev >= 2`.
    pub board2: Option<UsbSwitchBoard2Status>,
}

impl UsbSwitchStatus {
    /// High enable means both sides are detached; otherwise `select` picks the owner.
    pub fn mode(&self) -> Option<UsbSwitchMode> {
        if !self.supported {
            return None;
        }
        Some(if self.enable {
            UsbSwitchMode::Disconnected
        } else if self.select {
            UsbSwitchMode::Controlled
        } else {
            UsbSwitchMode::Controller
        })
    }

    pub const fn is_board2(&self) -> bool {
        self.hw_rev >= 2 && self.board2.is_some()
    }

    pub const fn slave_vbus_present(&self) -> Option<bool> {
        match self.board2 {
            Some(status) => Some(status.slave_vbus_present),
            None => None,
        }
    }

    pub const fn is_busy(&self) -> bool {
        match self.board2 {
            Some(status) => status.busy,
            None => false,
        }
    }

    pub const fn is_cooldown(&self) -> bool {
        match self.board2 {
            Some(status) => status.cooldown,
            None => false,
        }
    }

    pub const fn last_error(&self) -> UsbSwitchError {
        match self.board2 {
            Some(status) => status.last_error,
            None => UsbSwitchError::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    LedState(LedState),
    UsbSwitch(UsbSwitchStatus),
    MouseConfig(MouseConfigStatus),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    #[error("input report is {0} bytes, a reply needs at least 10")]
    TooShort(usize),
    #[error("unknown command byte {0:#04X} in input report")]
    UnknownCommand(u8),
    #[error("reply for command {command} carried unexpected field {field:#04X}")]
    UnexpectedField { command: u8, field: u8 },
}

pub fn keyboard_report(modifiers: u8, keys: [u8; 6]) -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::KEYBOARD;
    bytes[2] = modifiers;
    bytes[4..10].copy_from_slice(&keys);
    Payload(bytes)
}

/// Sent after reconnects and on leaving control so the target never keeps a stuck key.
pub const fn neutral_keyboard() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::KEYBOARD;
    Payload(bytes)
}

/// Coordinates are clamped here as a last defence; callers should already stay in range.
pub fn mouse_report(buttons: u8, x: u16, y: u16, wheel: i8) -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    let x = x.min(COORD_MAX);
    let y = y.min(COORD_MAX);
    bytes[0] = command::MOUSE;
    bytes[2] = buttons & button::SUPPORTED;
    bytes[3] = (x & 0xFF) as u8;
    bytes[4] = (x >> 8) as u8;
    bytes[5] = (y & 0xFF) as u8;
    bytes[6] = (y >> 8) as u8;
    bytes[7] = wheel as u8;
    Payload(bytes)
}

pub fn neutral_mouse(x: u16, y: u16) -> Payload {
    mouse_report(0, x, y, 0)
}

pub fn relative_mouse_report(buttons: u8, dx: i8, dy: i8, wheel: i8) -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::MOUSE_REL;
    bytes[2] = buttons & button::SUPPORTED;
    bytes[3] = dx as u8;
    bytes[4] = dy as u8;
    bytes[5] = wheel as u8;
    Payload(bytes)
}

pub const fn neutral_relative_mouse() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::MOUSE_REL;
    Payload(bytes)
}

pub const fn query_mouse_config() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::MOUSE_CONFIG;
    bytes[2] = mouse_config::QUERY;
    Payload(bytes)
}

pub fn set_mouse_config(topology: MouseTopology, flags: MouseConfigFlags) -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::MOUSE_CONFIG;
    bytes[2] = mouse_config::SET;
    bytes[3] = topology.as_byte();
    bytes[4] = flags.raw();
    Payload(bytes)
}

pub const fn query_led_state() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::LED_STATE;
    Payload(bytes)
}

pub const fn mcu_reset() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::MCU_RESET;
    Payload(bytes)
}

pub const fn usb_switch(mode: UsbSwitchMode) -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::USB_SWITCH;
    bytes[2] = mode.as_byte();
    Payload(bytes)
}

pub const fn query_usb_switch() -> Payload {
    let mut bytes = [0u8; PAYLOAD_LEN];
    bytes[0] = command::USB_SWITCH;
    bytes[2] = UsbSwitchMode::query_byte();
    Payload(bytes)
}

pub const fn is_known_command(byte: u8) -> bool {
    matches!(byte, 1..=8)
}

/// Accepts a bare 10-byte report or a leading zero report id; only the latter is stripped.
pub fn payload_from_input_report(raw: &[u8]) -> Option<[u8; PAYLOAD_LEN]> {
    if raw.len() >= PAYLOAD_LEN && is_known_command(raw[0]) {
        let mut payload = [0u8; PAYLOAD_LEN];
        payload.copy_from_slice(&raw[..PAYLOAD_LEN]);
        return Some(payload);
    }
    if raw.len() > PAYLOAD_LEN && raw[0] == 0 && is_known_command(raw[1]) {
        let mut payload = [0u8; PAYLOAD_LEN];
        payload.copy_from_slice(&raw[1..PAYLOAD_LEN + 1]);
        return Some(payload);
    }
    None
}

pub fn parse_reply(raw: &[u8]) -> Result<Reply, ReplyError> {
    if raw.len() < PAYLOAD_LEN {
        return Err(ReplyError::TooShort(raw.len()));
    }
    let payload = payload_from_input_report(raw).ok_or_else(|| {
        // Distinguish short vs unknown command so the UI can give a useful message.
        if is_known_command(raw[0]) {
            ReplyError::TooShort(raw.len())
        } else {
            ReplyError::UnknownCommand(raw[0])
        }
    })?;
    parse_payload(&payload)
}

pub fn parse_payload(payload: &[u8; PAYLOAD_LEN]) -> Result<Reply, ReplyError> {
    match payload[0] {
        command::LED_STATE => Ok(Reply::LedState(LedState::from_raw(payload[2]))),
        command::USB_SWITCH => {
            if payload[2] != UsbSwitchMode::query_byte() {
                return Err(ReplyError::UnexpectedField {
                    command: command::USB_SWITCH,
                    field: payload[2],
                });
            }
            let hw_rev = payload[6];
            let board2 = if hw_rev >= 2 {
                let flags = payload[7];
                let state_cfg = payload[8];
                let diag = payload[9];
                Some(UsbSwitchBoard2Status {
                    master_power: flags & 0x01 != 0,
                    slave_power: flags & 0x02 != 0,
                    slave_vbus_present: flags & 0x04 != 0,
                    busy: flags & 0x08 != 0,
                    cooldown: flags & 0x10 != 0,
                    target_mode: UsbSwitchMode::from_byte(state_cfg & 0x03)
                        .unwrap_or(UsbSwitchMode::Disconnected),
                    phase: UsbSwitchPhase::from_byte((state_cfg >> 2) & 0x07),
                    last_error: UsbSwitchError::from_byte(diag & 0x0F),
                    event_seq: (diag >> 4) & 0x0F,
                })
            } else {
                None
            };
            Ok(Reply::UsbSwitch(UsbSwitchStatus {
                power: payload[3] != 0,
                select: payload[4] != 0,
                enable: payload[5] != 0,
                supported: hw_rev != 0,
                hw_rev,
                board2,
            }))
        }
        command::MOUSE_CONFIG => {
            if payload[2] != mouse_config::STATUS {
                return Err(ReplyError::UnexpectedField {
                    command: command::MOUSE_CONFIG,
                    field: payload[2],
                });
            }
            let topology =
                MouseTopology::from_byte(payload[3]).ok_or(ReplyError::UnexpectedField {
                    command: command::MOUSE_CONFIG,
                    field: payload[3],
                })?;
            let mouse_protocol =
                HidProtocol::from_byte(payload[5]).ok_or(ReplyError::UnexpectedField {
                    command: command::MOUSE_CONFIG,
                    field: payload[5],
                })?;
            let keyboard_protocol =
                HidProtocol::from_byte(payload[6]).ok_or(ReplyError::UnexpectedField {
                    command: command::MOUSE_CONFIG,
                    field: payload[6],
                })?;
            Ok(Reply::MouseConfig(MouseConfigStatus {
                topology,
                flags: MouseConfigFlags::from_raw(payload[4]),
                mouse_protocol,
                keyboard_protocol,
                configured: payload[7] != 0,
            }))
        }
        other => Err(ReplyError::UnknownCommand(other)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    LedState,
    UsbSwitchStatus,
    MouseConfig,
}

impl ReplyKind {
    pub const fn matches(self, reply: &Reply) -> bool {
        matches!(
            (self, reply),
            (Self::LedState, Reply::LedState(_))
                | (Self::UsbSwitchStatus, Reply::UsbSwitch(_))
                | (Self::MouseConfig, Reply::MouseConfig(_))
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LedState => "keyboard LED state",
            Self::UsbSwitchStatus => "USB switch status",
            Self::MouseConfig => "mouse configuration",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_report_layout_matches_firmware() {
        let payload = keyboard_report(
            modifier::LEFT_CTRL | modifier::LEFT_ALT,
            [0x4C, 0, 0, 0, 0, 0],
        );
        assert_eq!(payload.as_bytes(), &[1, 0, 0x05, 0, 0x4C, 0, 0, 0, 0, 0]);
        assert_eq!(payload.command(), command::KEYBOARD);
    }

    #[test]
    fn ctrl_alt_del_golden_payload() {
        let payload = keyboard_report(
            modifier::LEFT_CTRL | modifier::LEFT_ALT,
            [0x4C, 0, 0, 0, 0, 0],
        );
        assert_eq!(payload.to_string(), "01 00 05 00 4C 00 00 00 00 00");
    }

    #[test]
    fn mouse_report_encodes_little_endian_coordinates() {
        let payload = mouse_report(button::LEFT, 0x1234, 0x4321, -1);
        assert_eq!(
            payload.as_bytes(),
            &[2, 0, 0x01, 0x34, 0x12, 0x21, 0x43, 0xFF, 0, 0]
        );
    }

    #[test]
    fn mouse_buttons_are_masked_to_the_supported_set() {
        let payload = mouse_report(0xFF, 0, 0, 0);
        assert_eq!(payload.byte(2), button::SUPPORTED);
    }

    #[test]
    fn mouse_coordinates_are_clamped_to_the_firmware_range() {
        // The HID descriptor accepts 0..=32767; encoding must not wrap.
        let payload = mouse_report(0, 60_000, 40_000, 0);
        assert_eq!(
            u16::from_le_bytes([payload.byte(3), payload.byte(4)]),
            COORD_MAX
        );
        assert_eq!(
            u16::from_le_bytes([payload.byte(5), payload.byte(6)]),
            COORD_MAX
        );
    }

    #[test]
    fn only_plain_pointer_movements_are_mergeable() {
        assert!(mouse_report(0, 10, 20, 0).is_mouse_move());
        assert!(!mouse_report(button::LEFT, 10, 20, 0).is_mouse_move());
        assert!(!mouse_report(0, 10, 20, -1).is_mouse_move());
        assert!(!neutral_keyboard().is_mouse_move());
    }

    #[test]
    fn relative_mouse_report_layout_matches_the_firmware() {
        let payload = relative_mouse_report(button::LEFT | button::BACK, -1, 1, -2);
        assert_eq!(
            payload.as_bytes(),
            &[7, 0, 0x09, 0xFF, 0x01, 0xFE, 0, 0, 0, 0]
        );
        assert_eq!(payload.command(), command::MOUSE_REL);
    }

    #[test]
    fn neutral_relative_mouse_releases_buttons_without_motion() {
        assert_eq!(
            neutral_relative_mouse().as_bytes(),
            &[7, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn only_plain_relative_movements_are_mergeable() {
        assert!(relative_mouse_report(0, 5, -5, 0).is_relative_mouse_move());
        assert!(!relative_mouse_report(button::LEFT, 5, 0, 0).is_relative_mouse_move());
        assert!(!relative_mouse_report(0, 0, 0, 1).is_relative_mouse_move());
        assert!(!mouse_report(0, 1, 2, 0).is_relative_mouse_move());
        assert!(!neutral_relative_mouse().is_mouse_move());
    }

    #[test]
    fn back_and_forward_buttons_survive_the_supported_mask() {
        assert_eq!(button::SUPPORTED, 0x1F);
        let payload = mouse_report(button::BACK | button::FORWARD, 0, 0, 0);
        assert_eq!(payload.byte(2), 0x18);
    }

    #[test]
    fn mouse_config_encodes_query_and_set_frames() {
        assert_eq!(
            query_mouse_config().as_bytes(),
            &[8, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        let flags = MouseConfigFlags::for_set(true, true);
        assert_eq!(
            set_mouse_config(MouseTopology::BootOnly, flags).as_bytes(),
            &[8, 0, 1, 1, 3, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn mouse_config_status_parses_topology_and_protocol() {
        // 8 0 0x80 topology flags mouse_proto kb_proto configured ...
        let raw = [8u8, 0, 0x80, 0, 1, 0, 1, 1, 0, 0];
        match parse_reply(&raw) {
            Ok(Reply::MouseConfig(status)) => {
                assert_eq!(status.topology, MouseTopology::Dual);
                assert!(status.flags.strict_3byte());
                assert_eq!(status.mouse_protocol, HidProtocol::Boot);
                assert_eq!(status.keyboard_protocol, HidProtocol::Report);
                assert!(status.configured);
                assert!(status.relative_active());
                assert!(status.supports_relative());
                assert!(status.supports_absolute());
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn mouse_config_topology_alone_can_force_relative() {
        let boot_only = MouseConfigStatus {
            topology: MouseTopology::BootOnly,
            flags: MouseConfigFlags::default(),
            mouse_protocol: HidProtocol::Report,
            keyboard_protocol: HidProtocol::Report,
            configured: true,
        };
        assert!(boot_only.relative_active());
        assert!(boot_only.supports_relative());
        assert!(!boot_only.supports_absolute());

        let abs_only = MouseConfigStatus {
            topology: MouseTopology::AbsOnly,
            ..boot_only
        };
        assert!(!abs_only.relative_active());
        assert!(!abs_only.supports_relative());
        assert!(abs_only.supports_absolute());
    }

    #[test]
    fn mouse_config_reply_with_an_unknown_topology_is_rejected() {
        let raw = [8u8, 0, 0x80, 3, 0, 1, 1, 0, 0, 0];
        assert!(matches!(
            parse_reply(&raw),
            Err(ReplyError::UnexpectedField {
                command: 8,
                field: 3
            })
        ));
    }

    #[test]
    fn mouse_config_reply_with_a_wrong_marker_is_rejected() {
        let raw = [8u8, 0, 1, 0, 0, 1, 1, 0, 0, 0];
        assert!(matches!(
            parse_reply(&raw),
            Err(ReplyError::UnexpectedField {
                command: 8,
                field: 1
            })
        ));
    }

    #[test]
    fn hidapi_buffer_adds_the_report_id_placeholder_only_once() {
        let payload = keyboard_report(modifier::LEFT_SHIFT, [0x04, 0, 0, 0, 0, 0]);
        let buffer = payload.for_hidapi_write();
        assert_eq!(buffer.len(), 11);
        assert_eq!(buffer[0], 0);
        assert_eq!(&buffer[1..], payload.as_bytes());
    }

    #[test]
    fn neutral_reports_are_all_zero_after_the_command_byte() {
        assert_eq!(
            neutral_keyboard().as_bytes(),
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            neutral_mouse(10, 20).as_bytes(),
            &[2, 0, 0, 10, 0, 20, 0, 0, 0, 0]
        );
    }

    #[test]
    fn led_reply_reads_payload_index_two() {
        // Firmware: reply[0] = 3, reply[2] = keyboard_leds.
        let raw = [3u8, 0, 0b101, 0, 0, 0, 0, 0, 0, 0];
        match parse_reply(&raw) {
            Ok(Reply::LedState(state)) => {
                assert!(state.num_lock());
                assert!(!state.caps_lock());
                assert!(state.scroll_lock());
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn usb_switch_query_reply_maps_all_three_modes() {
        let mut raw = [0u8; 10];
        raw[0] = 6;
        raw[2] = 3;
        raw[3] = 1;
        raw[6] = 1;

        raw[5] = 1;
        let status = match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => status,
            other => panic!("unexpected reply {other:?}"),
        };
        assert_eq!(status.mode(), Some(UsbSwitchMode::Disconnected));

        raw[5] = 0;
        raw[4] = 0;
        let status = match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => status,
            other => panic!("unexpected reply {other:?}"),
        };
        assert_eq!(status.mode(), Some(UsbSwitchMode::Controller));

        raw[4] = 1;
        let status = match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => status,
            other => panic!("unexpected reply {other:?}"),
        };
        assert_eq!(status.mode(), Some(UsbSwitchMode::Controlled));
    }

    #[test]
    fn usb_switch_reply_without_hardware_support_is_explicit() {
        let raw = [6u8, 0, 3, 0, 0, 0, 0, 0, 0, 0];
        match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => {
                assert!(!status.supported);
                assert_eq!(status.hw_rev, 0);
                assert_eq!(status.board2, None);
                assert_eq!(status.mode(), None);
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn usb_switch_board1_reply_ignores_dirty_trailing_bytes() {
        // Legacy Board1 firmware could leave payload[7] = 1 from a prior CMD_MOUSE_CFG reply.
        let raw = [6u8, 0, 3, 1, 0, 0, 1, 0xFF, 0xAA, 0x55];
        match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => {
                assert!(status.supported);
                assert_eq!(status.hw_rev, 1);
                assert_eq!(status.board2, None);
                assert!(!status.is_board2());
                assert_eq!(status.slave_vbus_present(), None);
                assert!(!status.is_busy());
                assert!(!status.is_cooldown());
                assert_eq!(status.last_error(), UsbSwitchError::None);
                assert_eq!(status.mode(), Some(UsbSwitchMode::Controller));
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn usb_switch_board2_reply_decodes_all_telemetry_fields() {
        // Slave connected, SLV_VBUS present, cooldown active, target=Controlled, phase=Cooldown(7),
        // t2_preset=1, last_error=SlaveVbusLost(3), event_seq=0xA.
        let flags = 0x02 | 0x04 | 0x10;
        let state_cfg = 2 | (7 << 2) | (1 << 5);
        let diag = 3 | (0xA << 4);
        let raw = [6u8, 0, 3, 1, 1, 0, 2, flags, state_cfg, diag];
        match parse_reply(&raw) {
            Ok(Reply::UsbSwitch(status)) => {
                assert!(status.supported);
                assert_eq!(status.hw_rev, 2);
                assert!(status.is_board2());
                assert_eq!(status.mode(), Some(UsbSwitchMode::Controlled));
                assert_eq!(status.slave_vbus_present(), Some(true));
                assert!(!status.is_busy());
                assert!(status.is_cooldown());
                assert_eq!(status.last_error(), UsbSwitchError::SlaveVbusLost);
                let b2 = status.board2.expect("board2 telemetry");
                assert!(!b2.master_power);
                assert!(b2.slave_power);
                assert!(b2.slave_vbus_present);
                assert!(!b2.busy);
                assert!(b2.cooldown);
                assert_eq!(b2.target_mode, UsbSwitchMode::Controlled);
                assert_eq!(b2.phase, UsbSwitchPhase::Cooldown);
                assert_eq!(b2.last_error, UsbSwitchError::SlaveVbusLost);
                assert_eq!(b2.event_seq, 0xA);
            }
            other => panic!("unexpected reply {other:?}"),
        }
    }

    #[test]
    fn usb_switch_reply_with_wrong_query_marker_is_rejected() {
        let raw = [6u8, 0, 1, 0, 0, 0, 1, 0, 0, 0];
        assert!(matches!(
            parse_reply(&raw),
            Err(ReplyError::UnexpectedField {
                command: 6,
                field: 1
            })
        ));
    }

    #[test]
    fn short_reply_is_rejected_without_reading_past_the_buffer() {
        assert_eq!(parse_reply(&[3, 0]), Err(ReplyError::TooShort(2)));
    }

    #[test]
    fn report_with_leading_zero_report_id_is_accepted() {
        let raw = [0u8, 3, 0, 0b010, 0, 0, 0, 0, 0, 0, 0];
        let payload = payload_from_input_report(&raw).expect("payload");
        assert_eq!(payload[0], 3);
        assert_eq!(payload[2], 0b010);
    }

    #[test]
    fn unnumbered_report_does_not_lose_its_command_byte() {
        let raw = [3u8, 0, 0b001, 0, 0, 0, 0, 0, 0, 0];
        let payload = payload_from_input_report(&raw).expect("payload");
        assert_eq!(payload[0], 3);
        assert_eq!(payload[2], 0b001);
    }

    #[test]
    fn reply_kind_matching_is_typed() {
        let led = Reply::LedState(LedState::default());
        assert!(ReplyKind::LedState.matches(&led));
        assert!(!ReplyKind::UsbSwitchStatus.matches(&led));
    }
}
