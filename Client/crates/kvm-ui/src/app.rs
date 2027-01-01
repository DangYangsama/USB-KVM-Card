//! Application state and per frame update loop; devices only via [`PlatformBackend`].

use std::time::Duration;

use egui::{Context, FontDefinitions, TextureHandle, TextureOptions, ViewportCommand};
use kvm_core::config::{
    Config, LanguagePref, MouseModePref, RecordingFormatPref, ScreenshotAction,
};
use kvm_core::keyboard::KeyOutcome;
use kvm_core::mouse::MouseButton;
use kvm_core::protocol;
use kvm_core::{
    geometry, LinkState, MouseConfigFlags, MouseConfigStatus, MouseMode, MouseTopology, Payload,
    PhysicalKey, RelativeAccumulator, Reply, ReplyKind, SendPlan, UsbSwitchError, UsbSwitchMode,
};

use crate::commands::{
    ExternalVideoFrame, PlatformBackend, PlatformCapabilities, PlatformCommand, PlatformEvent,
    ScreenshotOutcome, ScreenshotTarget, TaskOutcome, VideoFrame,
};
use crate::dialogs::{Dialog, ImportReportState};
use crate::i18n::Lang;
use crate::input;
use crate::state::{
    AudioDevice, AudioState, ControlPhase, FpsMeter, FrameStats, PauseReason, RecordingState,
    TaskState, Toast, Tone, UsbState, VideoDevice, VideoInfo, VideoMode,
};
use crate::theme::{self, Theme};

/// Slow enough to stay out of the way of typing; one query is a ten-byte report.
const LED_POLL_INTERVAL: f64 = 2.0;
/// Mouse protocol poll interval; drives Auto mode.
const MOUSE_POLL_INTERVAL: f64 = 1.0;
const MOUSE_RETRY_INTERVAL: f64 = 10.0;
/// Give-up point for a topology change.
const MOUSE_CONFIG_TIMEOUT: f64 = 4.0;
/// Delay before re-reading the topology after USB2 re-enumerates.
const MOUSE_CONFIG_SETTLE: f64 = 0.6;
/// The target updates its LED cache asynchronously after the key release.
const LED_LOCK_KEY_DELAY: f64 = 0.25;
/// Tasks this short stay silent: a one-shot chord must not rearrange the interface.
const TASK_PROGRESS_MIN_DURATION: Duration = Duration::from_millis(150);
/// The worker confirms a USB switch via active push or fallback query; this is the give-up point.
const USB_CONFIRM_TIMEOUT: f64 = 2.5;
/// Low-frequency fallback poll while the USB controls are visible.
const USB_POLL_INTERVAL: f64 = 2.0;
/// Fallback refresh to clear cooldown if the firmware push is missed.
const USB_COOLDOWN_REFRESH: f64 = 0.4;
const USB_RETRY_DELAYS: [f64; 3] = [1.0, 2.0, 5.0];

pub(crate) enum VideoTexture {
    Cpu(TextureHandle),
    External(egui::TextureId),
}

impl VideoTexture {
    pub(crate) fn id(&self) -> egui::TextureId {
        match self {
            Self::Cpu(handle) => handle.id(),
            Self::External(id) => *id,
        }
    }
}

pub struct KvmApp {
    pub(crate) config: Config,
    backend: Box<dyn PlatformBackend>,
    pub(crate) capabilities: PlatformCapabilities,
    pub(crate) theme: Theme,
    /// Fonts installed on the first frame; the shell supplies them so this crate stays I/O free.
    fonts: FontDefinitions,
    theme_installed: bool,
    /// egui frame clock in seconds; `std::time::Instant` is unavailable on the Web.
    pub(crate) now: f64,

    // Video
    pub(crate) video_devices: Vec<VideoDevice>,
    /// Modes the selected device reported, largest first.
    pub(crate) video_modes: Vec<VideoMode>,
    pub(crate) video_modes_device: Option<u32>,
    pub(crate) video_modes_pending: bool,
    pub(crate) video_state: LinkState,
    pub(crate) video_info: Option<VideoInfo>,
    pub(crate) texture: Option<VideoTexture>,
    last_external_sequence: u64,
    pub(crate) frame: FrameStats,
    fps: FpsMeter,

    // Audio
    pub(crate) audio_devices: Vec<AudioDevice>,
    pub(crate) audio_state: AudioState,
    pub(crate) audio_requested: bool,

    // HID
    pub(crate) hid_state: LinkState,
    pub(crate) usb: UsbState,
    pub(crate) led: Option<kvm_core::protocol::LedState>,
    /// One status query per kind in flight; silent failures keep the last value.
    pub(crate) led_query_pending: bool,
    pub(crate) usb_query_pending: bool,
    led_refresh_at: Option<f64>,
    led_polling: bool,
    led_poll_next: Option<f64>,
    usb_refresh_at: Option<f64>,
    usb_poll_next: Option<f64>,
    usb_last_event_seq: Option<u8>,
    usb_retry_attempt: usize,
    /// Set only for a user-requested switch; only a matching reply confirms it.
    usb_requested: Option<UsbSwitchMode>,
    usb_request_deadline: Option<f64>,

    // Input
    pub(crate) keyboard: kvm_core::KeyboardState,
    mouse: kvm_core::MouseState,
    wheel: kvm_core::WheelAccumulator,
    relative: RelativeAccumulator,
    relative_buttons: u8,
    pub(crate) mouse_status: Option<MouseConfigStatus>,
    pub(crate) mouse_query_pending: bool,
    /// Old firmware without `CMD_MOUSE_CFG`; relative mode is unavailable.
    pub(crate) mouse_config_unsupported: bool,
    mouse_config_failures: u8,
    mouse_refresh_at: Option<f64>,
    mouse_config_requested: Option<MouseTopology>,
    mouse_config_deadline: Option<f64>,
    pub(crate) mouse_topology_busy: bool,
    mouse_mode_applied: Option<MouseMode>,
    mouse_mode_changed: bool,
    cursor_captured: bool,
    /// True on Web when pointer lock was rejected/released while relative mode is still active.
    pub(crate) cursor_lock_needs_gesture: bool,
    /// Modifier bits held via physical key events; wins over egui's side-agnostic snapshot.
    physical_modifiers: u8,
    pub(crate) control_enabled: bool,
    pub(crate) control: ControlPhase,
    /// The backend hook currently owns the local keyboard.
    keyboard_capture: bool,
    /// Armed on entering live control when lock-key auto-sync is enabled; runs once.
    lock_sync_pending: bool,
    pub(crate) task: TaskState,

    // Layout
    pub(crate) dialog: Dialog,
    /// Set when a dialog was already open at frame start; stops a click from closing it.
    pub(crate) dialog_was_open: bool,
    pub(crate) toasts: Vec<Toast>,
    pub(crate) video_rect: egui::Rect,
    pub(crate) content_rect: egui::Rect,
    /// Draft of the "Send text" dialog so reopening is not a blank page; never persisted.
    pub(crate) text_draft: String,
    pub(crate) fullscreen: bool,
    window_fitted: bool,
    pub(crate) screenshot_pending: bool,
    pub(crate) last_screenshot: Option<String>,
    pub(crate) recording: RecordingState,
    local_paste_pending: bool,
    exit_requested: bool,
}

impl KvmApp {
    pub fn new(config: Config, backend: Box<dyn PlatformBackend>) -> Self {
        let theme = Theme::new(config.interface.theme);
        let capabilities = backend.capabilities();
        Self {
            config,
            backend,
            capabilities,
            theme,
            fonts: theme::default_fonts(),
            theme_installed: false,
            now: 0.0,
            video_devices: Vec::new(),
            video_modes: Vec::new(),
            video_modes_device: None,
            video_modes_pending: false,
            video_state: LinkState::Disconnected,
            video_info: None,
            texture: None,
            last_external_sequence: 0,
            frame: FrameStats::default(),
            fps: FpsMeter::default(),
            audio_devices: Vec::new(),
            audio_state: AudioState::default(),
            audio_requested: false,
            hid_state: LinkState::Disconnected,
            usb: UsbState::default(),
            led: None,
            led_query_pending: false,
            usb_query_pending: false,
            led_refresh_at: None,
            led_polling: false,
            led_poll_next: None,
            usb_refresh_at: None,
            usb_poll_next: None,
            usb_last_event_seq: None,
            usb_retry_attempt: 0,
            usb_requested: None,
            usb_request_deadline: None,
            keyboard: kvm_core::KeyboardState::new(),
            mouse: kvm_core::MouseState::new(),
            wheel: kvm_core::WheelAccumulator::new(),
            relative: RelativeAccumulator::new(),
            relative_buttons: 0,
            mouse_status: None,
            mouse_query_pending: false,
            mouse_config_unsupported: false,
            mouse_config_failures: 0,
            mouse_refresh_at: None,
            mouse_config_requested: None,
            mouse_config_deadline: None,
            mouse_topology_busy: false,
            mouse_mode_applied: None,
            mouse_mode_changed: false,
            cursor_captured: false,
            cursor_lock_needs_gesture: false,
            physical_modifiers: 0,
            control_enabled: false,
            control: ControlPhase::Off,
            keyboard_capture: false,
            lock_sync_pending: false,
            task: TaskState::default(),
            dialog: Dialog::None,
            dialog_was_open: false,
            toasts: Vec::new(),
            video_rect: egui::Rect::NOTHING,
            content_rect: egui::Rect::NOTHING,
            text_draft: String::new(),
            fullscreen: false,
            window_fitted: false,
            screenshot_pending: false,
            last_screenshot: None,
            recording: RecordingState::default(),
            local_paste_pending: false,
            exit_requested: false,
        }
    }

    /// Replaces the interface fonts; the shell passes host typefaces already in memory.
    pub fn with_fonts(mut self, fonts: FontDefinitions) -> Self {
        self.fonts = fonts;
        self
    }

    /// Read-only configuration, used by the desktop shell when saving.
    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn lang(&self) -> Lang {
        Lang::new(self.config.interface.language)
    }

    /// Translate one interface string into the current language.
    pub(crate) fn t(&self, english: &'static str) -> &'static str {
        self.lang().t(english)
    }

    pub fn wants_exit(&self) -> bool {
        self.exit_requested
    }

    /// Called once when the window closes: release everything, then stop workers.
    pub fn shutdown(&mut self) {
        self.sync_keyboard_capture(false);
        if self.recording.active || self.recording.pending {
            self.recording.active = false;
            self.recording.pending = false;
            self.backend.send(PlatformCommand::StopRecording);
        }
        if self.audio_requested || self.audio_state.active {
            self.audio_requested = false;
            self.backend.send(PlatformCommand::SetAudioMonitor {
                enabled: false,
                device_index: None,
                volume: self.config.audio.volume,
            });
        }
        self.keyboard.release_all();
        self.mouse.release_all();
        self.relative_buttons = 0;
        self.backend.send(PlatformCommand::SendPayloads(vec![
            kvm_core::protocol::neutral_keyboard(),
            self.mouse.release_payload(),
            kvm_core::protocol::neutral_relative_mouse(),
        ]));
        self.backend
            .send(PlatformCommand::SaveConfig(Box::new(self.config.clone())));
        self.backend.send(PlatformCommand::Shutdown);
    }

    pub fn start(&mut self) {
        self.backend.send(PlatformCommand::RefreshVideoDevices);
        if self.capabilities.audio_monitoring {
            self.backend.send(PlatformCommand::RefreshAudioDevices);
        }
        self.backend.send(PlatformCommand::ConnectHid);
        if self.config.video.autoconnect {
            if let Some(device) = self.preferred_device() {
                self.connect_video(device);
            }
        }
    }

    /// Feeds keys captured by a platform hook into the frame before egui consumes it.
    pub fn inject_captured_keys(&mut self, raw_input: &mut egui::RawInput) {
        for captured in self.backend.take_captured_keys() {
            raw_input.events.push(egui::Event::Key {
                key: captured.key,
                physical_key: Some(captured.key),
                pressed: captured.pressed,
                repeat: captured.repeat,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Notifications, the FPS meter and the tests all share egui's monotonic time.
        self.now = ctx.input(|input| input.time);
        if !self.theme_installed {
            theme::install(
                &ctx,
                self.config.interface.theme,
                std::mem::take(&mut self.fonts),
            );
            self.theme_installed = true;
        }
        // A compositor shortcut can leave full screen without the toolbar; keep both in sync.
        if let Some(fullscreen) = ctx.input(|input| input.viewport().fullscreen) {
            self.fullscreen = fullscreen;
        }

        self.drain_events(&ctx);
        self.take_frames(&ctx);
        self.fit_window_once(&ctx);
        self.sync_mouse_mode();
        self.sync_control(&ctx);
        self.handle_input(&ctx);
        self.service_queries();

        self.dialog_was_open = self.dialog.is_open();
        self.draw_toolbar(ui);
        if self.config.interface.show_panel {
            self.draw_panel(ui);
        }
        self.draw_status_bar(ui);
        self.draw_video(ui);
        self.draw_dialogs(&ctx);
        self.draw_toasts(&ctx);
        // After every widget, so clicking "Start control" captures the cursor this frame.
        self.sync_cursor_capture(&ctx);

        self.after_frame(&ctx);
    }

    pub(crate) fn preferred_device(&self) -> Option<VideoDevice> {
        let prefs = &self.config.video;
        // Identical capture cards share a model string; match the name+index pair first.
        if let (Some(name), Some(index)) = (&prefs.device_name, prefs.device_index) {
            if let Some(device) = self
                .video_devices
                .iter()
                .find(|device| &device.name == name && device.index == index)
            {
                return Some(device.clone());
            }
        }
        if let Some(name) = &prefs.device_name {
            if let Some(device) = self
                .video_devices
                .iter()
                .find(|device| &device.name == name)
            {
                return Some(device.clone());
            }
        }
        if let Some(index) = prefs.device_index {
            if let Some(device) = self
                .video_devices
                .iter()
                .find(|device| device.index == index)
            {
                return Some(device.clone());
            }
        }
        self.video_devices.first().cloned()
    }

    pub(crate) fn has_duplicate_device_name(&self, device: &VideoDevice) -> bool {
        self.video_devices
            .iter()
            .filter(|other| other.name == device.name)
            .count()
            > 1
    }

    /// Display label that disambiguates identical capture cards.
    pub(crate) fn device_label(&self, device: &VideoDevice) -> String {
        if self.has_duplicate_device_name(device) {
            format!("{}  #{}", device.name, device.index)
        } else {
            device.name.clone()
        }
    }

    /// Falls back to the name when the stored index is gone, matching [`Self::preferred_device`].
    pub(crate) fn is_selected_device(&self, device: &VideoDevice) -> bool {
        let prefs = &self.config.video;
        if prefs.device_name.as_deref() != Some(device.name.as_str()) {
            return false;
        }
        match prefs.device_index {
            Some(index) => {
                device.index == index
                    || !self
                        .video_devices
                        .iter()
                        .any(|other| other.name == device.name && other.index == index)
            }
            None => true,
        }
    }

    pub(crate) fn requested_mode(&self) -> VideoMode {
        VideoMode::new(
            self.config.video.width,
            self.config.video.height,
            self.config.video.fps,
        )
    }

    pub(crate) fn active_device_name(&self) -> Option<&str> {
        self.video_info
            .as_ref()
            .map(|info| info.device.as_str())
            .or(self.config.video.device_name.as_deref())
    }

    fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        let text = text.into();
        log::debug!("toast [{tone:?}] {text}");
        self.toasts.push(Toast::new(tone, text, self.now));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub(crate) fn push_notice(&mut self, tone: Tone, text: String) {
        self.toast(tone, text);
    }

    /// Manual reset: always send neutral reports, since the target may hold keys we never saw.
    pub(crate) fn row_release_all(&mut self) {
        self.keyboard.release_all();
        self.mouse.release_all();
        self.relative_buttons = 0;
        self.relative.reset();
        self.wheel.reset();
        self.physical_modifiers = 0;
        self.send_payloads(vec![
            kvm_core::protocol::neutral_keyboard(),
            self.mouse.release_payload(),
            kvm_core::protocol::neutral_relative_mouse(),
        ]);
    }

    fn send_payloads(&mut self, payloads: Vec<Payload>) {
        if payloads.is_empty() {
            return;
        }
        self.backend.send(PlatformCommand::SendPayloads(payloads));
    }

    /// Priority path: a plain `SendPayloads` is dropped when the writer queue is full.
    fn queue_release_reports(&mut self) {
        let position = if self.mouse.has_position() {
            let position = self.mouse.position();
            Some((position.x, position.y))
        } else {
            None
        };
        self.backend.send(PlatformCommand::SendRelease { position });
    }

    fn drain_events(&mut self, ctx: &Context) {
        for event in self.backend.poll_events() {
            match event {
                PlatformEvent::VideoDevices(devices) => {
                    let previous = self.video_devices.len();
                    self.video_devices = devices;
                    if self.config.video.autoconnect
                        && self.video_state == LinkState::Disconnected
                        && previous != self.video_devices.len()
                    {
                        if let Some(device) = self.preferred_device() {
                            self.connect_video(device);
                        }
                    }
                    // Settings may open before the first enumeration; fetch modes once available.
                    if self.video_state == LinkState::Disconnected
                        && matches!(self.dialog, Dialog::Settings(_))
                        && self.video_modes_device.is_none()
                        && !self.video_modes_pending
                    {
                        if let Some(device) = self.preferred_device() {
                            self.request_modes(device.index, device.name);
                        }
                    }
                }
                PlatformEvent::VideoChanged { state, info } => {
                    self.video_state = state.clone();
                    match &state {
                        LinkState::Ready => {
                            let summary = info
                                .as_ref()
                                .map(|info| {
                                    format!("{} · {}", info.actual.resolution_label(), info.format)
                                })
                                .unwrap_or_else(|| self.t("connected").to_string());
                            self.video_info = info;
                            self.last_external_sequence = 0;
                            self.fps.reset();
                            self.frame = FrameStats::default();
                            if self.config.control.start_control_on_connect {
                                self.control_enabled = true;
                            }
                            // Spell out the mode so a wrong (blurry) one is obvious instead of a bug.
                            self.toast(Tone::Success, self.lang().video_line(&summary));
                        }
                        LinkState::Failed(message) => {
                            if self.recording.active || self.recording.pending {
                                self.stop_recording();
                            }
                            self.video_info = None;
                            self.texture = None;
                            self.last_external_sequence = 0;
                            self.toast(Tone::Danger, self.lang().video_line(message));
                        }
                        _ => {
                            if self.recording.active || self.recording.pending {
                                self.stop_recording();
                            }
                            if self.video_info.is_some() || self.texture.is_some() {
                                self.video_info = None;
                                self.texture = None;
                                self.last_external_sequence = 0;
                            }
                        }
                    }
                    // Persist the opened device and read its modes now; no separate "Scan" step.
                    if let Some(info) = self.video_info.clone() {
                        self.config.video.device_name = Some(info.device.clone());
                        let index = self.config.video.device_index.or_else(|| {
                            self.video_devices
                                .iter()
                                .find(|device| device.name == info.device)
                                .map(|device| device.index)
                        });
                        if let Some(index) = index {
                            self.request_modes(index, info.device);
                        }
                    }
                }
                PlatformEvent::VideoModes {
                    device_index,
                    device_name,
                    modes,
                } => {
                    if self.video_modes_device == Some(device_index) {
                        log::info!("{device_name} reports {} mode(s)", modes.len());
                        self.video_modes = modes;
                        self.video_modes_pending = false;
                    } else {
                        log::debug!(
                            "ignoring a stale mode list from {device_name} (index {device_index})"
                        );
                    }
                }
                PlatformEvent::HidChanged(state) => {
                    let reconnected = state.is_ready() && self.hid_state != LinkState::Ready;
                    self.hid_state = state.clone();
                    if reconnected {
                        // Never replay an old held state: start from neutral.
                        self.keyboard.release_all();
                        self.mouse.release_all();
                        self.relative_buttons = 0;
                        self.relative.reset();
                        self.physical_modifiers = 0;
                        let mut payloads = vec![kvm_core::protocol::neutral_keyboard()];
                        // Without a position, sending (0, 0) would teleport the pointer to a corner.
                        if self.mouse.has_position() {
                            payloads.push(self.mouse.release_payload());
                        }
                        payloads.push(kvm_core::protocol::neutral_relative_mouse());
                        self.send_payloads(payloads);
                        self.toast(Tone::Success, self.t("Keyboard and mouse ready"));
                        self.reset_status_queries();
                        self.usb.error = None;
                        self.query_state_in_background();
                    }
                    if !state.is_ready() {
                        self.pause_status_queries();
                    }
                    if let LinkState::Failed(message) = &state {
                        self.toast(Tone::Danger, self.lang().keyboard_mouse_line(message));
                    }
                }
                PlatformEvent::Reply(reply) => match reply {
                    Reply::LedState(state) => {
                        self.led = Some(state);
                        self.led_query_pending = false;
                        if self.led_poll_active() {
                            self.led_poll_next = Some(self.now + LED_POLL_INTERVAL);
                        }
                        self.try_sync_lock_keys();
                    }
                    Reply::UsbSwitch(status) => {
                        self.usb_query_pending = false;
                        self.usb.status = Some(status);
                        let mode = status.mode();
                        if let Dialog::UsbSwitch { selected } = &mut self.dialog {
                            if selected.is_none() {
                                *selected = Some(mode);
                            }
                        }
                        let is_new_event = self.usb_last_event_seq != Some(status.event_seq);
                        if self.usb_poll_active() {
                            self.usb_poll_next = Some(self.now + USB_POLL_INTERVAL);
                        }
                        if status.busy {
                            self.usb.busy = true;
                        } else if status.last_error == UsbSwitchError::SlaveVbusLost && is_new_event
                        {
                            self.usb_last_event_seq = Some(status.event_seq);
                            self.usb_requested = None;
                            self.usb_request_deadline = None;
                            self.usb.busy = false;
                            self.usb_refresh_at = None;
                            self.usb_retry_attempt = 0;
                            let message = self
                                .t("Target USB power lost: shared USB port safely disconnected")
                                .to_string();
                            self.usb.error = Some(message.clone());
                            self.toast(Tone::Warning, message);
                        } else if matches!(
                            status.last_error,
                            UsbSwitchError::NoSlaveVbus | UsbSwitchError::Busy
                        ) && is_new_event
                        {
                            self.usb_last_event_seq = Some(status.event_seq);
                            self.usb_requested = None;
                            self.usb_request_deadline = None;
                            self.usb.busy = false;
                            self.usb_refresh_at = None;
                            self.usb_retry_attempt = 0;
                            let message = match status.last_error {
                                UsbSwitchError::NoSlaveVbus => {
                                    self.t("Target not connected; cannot switch to Target")
                                }
                                _ => self
                                    .t("USB switch is busy or cooling down; please retry shortly"),
                            }
                            .to_string();
                            self.usb.error = Some(message.clone());
                            self.toast(Tone::Warning, message);
                        } else {
                            self.usb_last_event_seq = Some(status.event_seq);
                            if let Some(requested) = self.usb_requested {
                                if mode == requested {
                                    self.usb_requested = None;
                                    self.usb_request_deadline = None;
                                    self.usb.busy = false;
                                    self.usb.error = None;
                                    self.usb_retry_attempt = 0;
                                    self.toast(
                                        Tone::Success,
                                        self.lang().usb_path(self.t(requested.label())),
                                    );
                                }
                            } else {
                                self.usb.busy = false;
                                if status.last_error == UsbSwitchError::None {
                                    self.usb.error = None;
                                }
                                self.usb_retry_attempt = 0;
                            }
                            if status.cooldown {
                                self.schedule_usb_refresh(USB_COOLDOWN_REFRESH);
                            } else {
                                self.usb_refresh_at = None;
                            }
                        }
                    }
                    Reply::MouseConfig(status) => {
                        self.mouse_query_pending = false;
                        self.mouse_config_failures = 0;
                        self.mouse_config_unsupported = false;
                        if self.mouse_status != Some(status) {
                            log::info!("firmware mouse status: {status:?}");
                        }
                        self.mouse_status = Some(status);
                        self.mouse_refresh_at = Some(self.now + MOUSE_POLL_INTERVAL);
                        if let Some(requested) = self.mouse_config_requested {
                            if status.topology == requested {
                                self.mouse_config_requested = None;
                                self.mouse_config_deadline = None;
                                self.mouse_topology_busy = false;
                                let suffix = if status.configured {
                                    self.t("the target re-enumerated")
                                } else {
                                    self.t("waiting for the target")
                                };
                                self.toast(
                                    Tone::Success,
                                    self.lang().controlled_topology(
                                        self.t(status.topology.label()),
                                        suffix,
                                    ),
                                );
                            }
                        }
                    }
                },
                PlatformEvent::QueryFailed { kind, message } => match kind {
                    ReplyKind::LedState => {
                        self.led_query_pending = false;
                    }
                    ReplyKind::MouseConfig => {
                        // Three timeouts mean old firmware; retry slowly so a reflash recovers.
                        self.mouse_query_pending = false;
                        self.mouse_config_failures = self.mouse_config_failures.saturating_add(1);
                        if self.mouse_config_failures >= 3 {
                            if !self.mouse_config_unsupported {
                                self.mouse_config_unsupported = true;
                                self.toast(
                                    Tone::Warning,
                                    self.t(
                                        "This firmware cannot report mouse modes. Relative mode \
                                         needs a firmware update; absolute control still works.",
                                    ),
                                );
                            }
                            self.mouse_refresh_at = Some(self.now + MOUSE_RETRY_INTERVAL);
                        } else {
                            self.mouse_refresh_at = Some(self.now + MOUSE_POLL_INTERVAL);
                        }
                        log::debug!("mouse configuration query failed: {message}");
                    }
                    ReplyKind::UsbSwitchStatus => {
                        self.usb_query_pending = false;
                        if self.usb_requested.take().is_some() || self.usb.busy {
                            self.usb.busy = false;
                            self.usb_request_deadline = None;
                            self.usb.error = Some(message.clone());
                            self.usb_retry_attempt = 0;
                            self.toast(Tone::Warning, self.lang().usb_switch_failed(&message));
                        } else {
                            self.usb.error = Some(message.clone());
                            if self.usb_retry_attempt < USB_RETRY_DELAYS.len() {
                                self.usb_refresh_at =
                                    Some(self.now + USB_RETRY_DELAYS[self.usb_retry_attempt]);
                                self.usb_retry_attempt += 1;
                            }
                        }
                    }
                },
                PlatformEvent::SendFailed(message) => {
                    // Writer overrun: stop control and force a neutral report, else it stays pressed.
                    log::warn!("HID write failed, stopping remote control: {message}");
                    self.keyboard.release_all();
                    self.mouse.release_all();
                    self.relative_buttons = 0;
                    self.relative.reset();
                    self.physical_modifiers = 0;
                    self.control_enabled = false;
                    self.usb.busy = false;
                    self.usb_requested = None;
                    self.usb_request_deadline = None;
                    self.usb.error = Some(message.clone());
                    self.led_query_pending = false;
                    self.usb_query_pending = false;
                    self.mouse_query_pending = false;
                    self.queue_release_reports();
                    self.toast(Tone::Danger, self.lang().report_not_sent(&message));
                }
                PlatformEvent::TaskProgress { sent, total } => {
                    self.task.sent = sent;
                    self.task.total = total;
                }
                PlatformEvent::TaskFinished(outcome) => {
                    // A one-shot task must not grow the Shortcuts card.
                    let shows_progress = self.task.shows_progress();
                    let silent = self.task.silent;
                    self.task.running = false;
                    self.task.silent = false;
                    match &outcome {
                        TaskOutcome::Completed { sent, total } => {
                            self.task.sent = *sent;
                            self.task.total = *total;
                            if silent {
                                self.schedule_led_refresh(LED_LOCK_KEY_DELAY);
                            } else {
                                if shows_progress {
                                    self.task.last_message = Some(self.lang().sent(*sent, *total));
                                }
                                self.toast(Tone::Success, self.lang().task_finished(*sent, *total));
                            }
                        }
                        TaskOutcome::Cancelled { sent, total } => {
                            self.task.sent = *sent;
                            self.task.total = *total;
                            if !silent {
                                self.task.last_message =
                                    Some(self.lang().cancelled_after(*sent, *total));
                                self.toast(
                                    Tone::Warning,
                                    self.lang().task_cancelled_after(*sent, *total),
                                );
                            }
                        }
                        TaskOutcome::Failed {
                            sent,
                            total,
                            message,
                        } => {
                            self.task.sent = *sent;
                            self.task.total = *total;
                            if silent {
                                log::warn!("lock key sync failed: {message}");
                            } else {
                                self.task.last_message = Some(message.clone());
                                self.toast(Tone::Danger, self.lang().task_failed(message));
                            }
                        }
                    }
                }
                PlatformEvent::ConfigImported { config, report } => {
                    self.config = *config;
                    self.apply_theme(ctx);
                    // Explicit import: write now, and allow replacing an unparsable file.
                    self.save_config_explicit();
                    self.dialog = Dialog::ImportReport(ImportReportState { report: *report });
                }
                PlatformEvent::ConfigImportFailed(message) => {
                    self.toast(Tone::Danger, message);
                }
                PlatformEvent::ConfigSaved(result) => match result {
                    // Saving is background and bulk; a toast per success would be noise.
                    Ok(()) => log::debug!("configuration saved"),
                    Err(message) => {
                        self.toast(Tone::Danger, self.lang().config_not_saved(&message))
                    }
                },
                PlatformEvent::Screenshot(result) => {
                    self.screenshot_pending = false;
                    match result {
                        Ok(ScreenshotOutcome::Saved(path)) => {
                            self.last_screenshot = Some(path.clone());
                            self.toast(Tone::Success, self.lang().saved(&path));
                        }
                        Ok(ScreenshotOutcome::Copied) => {
                            self.toast(Tone::Success, self.t("Screenshot copied to clipboard"));
                        }
                        // A cancelled save dialog is not an error; no red toast.
                        Err(message) if message == "cancelled" => {
                            log::debug!("screenshot cancelled by the user")
                        }
                        Err(message) => self.toast(Tone::Danger, self.lang().screenshot(&message)),
                    }
                }
                PlatformEvent::CaptureDirectoryPicked(path) => {
                    self.config.capture.save_dir = Some(path.clone());
                    if let Dialog::Settings(state) = &mut self.dialog {
                        state.draft.capture.save_dir = Some(path.clone());
                    }
                    self.save_config();
                    self.toast(Tone::Success, self.lang().save_folder_set(&path));
                }
                PlatformEvent::RecordingChanged {
                    active,
                    format,
                    with_audio,
                    error,
                } => {
                    let was_active = self.recording.active;
                    self.recording.pending = false;
                    self.recording.active = active;
                    if active {
                        if !was_active {
                            self.recording.started_at = Some(self.now);
                        }
                        self.recording.format = format.clone();
                        self.recording.with_audio = with_audio;
                    } else {
                        self.recording.started_at = None;
                        self.recording.format = None;
                        self.recording.with_audio = false;
                    }
                    if let Some(message) = error {
                        self.toast(Tone::Danger, self.lang().recording_failed(&message));
                    } else if active && !was_active {
                        let label = format.as_deref().unwrap_or("Video");
                        self.toast(
                            Tone::Accent,
                            self.lang().recording_started(label, with_audio),
                        );
                    }
                }
                PlatformEvent::RecordingFinished(result) => {
                    self.recording.active = false;
                    self.recording.pending = false;
                    self.recording.started_at = None;
                    self.recording.format = None;
                    self.recording.with_audio = false;
                    match result {
                        Ok(outcome) => {
                            self.recording.last_saved = Some(outcome.path.clone());
                            let duration = RecordingState::format_duration(outcome.duration_secs);
                            let size = RecordingState::format_bytes(outcome.bytes);
                            self.toast(
                                Tone::Success,
                                self.lang().recording_saved(&outcome.path, &duration, &size),
                            );
                        }
                        Err(message) if message == "cancelled" => {
                            log::debug!("recording save cancelled by the user");
                        }
                        Err(message) => {
                            self.toast(Tone::Danger, self.lang().recording_failed(&message));
                        }
                    }
                }
                PlatformEvent::Clipboard(text) => {
                    if self.local_paste_pending {
                        // Local paste requested while eframe's clipboard translation is disabled.
                        self.local_paste_pending = false;
                        if let Some(text) = text {
                            if ctx.text_edit_focused() {
                                ctx.input_mut(|input| {
                                    input.events.push(egui::Event::Paste(text));
                                });
                            }
                        }
                    } else if let Dialog::TextInput(state) = &mut self.dialog {
                        if let Some(text) = text {
                            state.set_text(text);
                        } else {
                            self.toast(Tone::Warning, self.t("Clipboard is empty or unavailable"));
                        }
                    }
                }
                PlatformEvent::AudioDevices(devices) => {
                    self.audio_devices = devices;
                }
                PlatformEvent::AudioChanged {
                    active,
                    device,
                    error,
                } => {
                    let was_active = self.audio_state.active;
                    self.audio_state = AudioState {
                        active,
                        device: device.clone(),
                        error: error.clone(),
                    };
                    self.audio_requested = active;
                    if let Some(message) = error {
                        self.toast(Tone::Danger, self.lang().audio_line(&message));
                    } else if active && !was_active {
                        let name = device.as_deref().unwrap_or(self.t("Audio"));
                        self.toast(Tone::Success, self.lang().audio_line(name));
                    } else if !active && was_active {
                        self.toast(Tone::Neutral, self.t("Audio monitoring stopped"));
                    }
                }
                PlatformEvent::FullscreenChanged(fullscreen) => {
                    self.fullscreen = fullscreen;
                }
                PlatformEvent::CursorLockChanged(locked) => {
                    if locked {
                        self.cursor_lock_needs_gesture = false;
                    } else {
                        if std::mem::take(&mut self.relative_buttons) != 0 {
                            self.send_payloads(vec![kvm_core::protocol::neutral_relative_mouse()]);
                        }
                        self.relative.reset();
                        if self.control.is_live() && self.relative_pointer() {
                            self.cursor_lock_needs_gesture = true;
                        }
                    }
                }
                PlatformEvent::Notice { tone, text } => self.toast(tone, text),
            }
        }
    }

    fn take_frames(&mut self, ctx: &Context) {
        // Prefer zero-copy external GPU textures when supplied by the backend (WebGL2).
        if let Some(external) = self.backend.take_external_frame() {
            self.apply_external_frame(external);
            return;
        }
        // One frame per repaint: looping re-uploaded a frame that arrived mid-upload.
        if let Some(frame) = self.backend.take_frame() {
            self.upload_frame(ctx, frame);
        }
    }

    fn apply_external_frame(&mut self, frame: ExternalVideoFrame) {
        let ExternalVideoFrame {
            texture_id,
            width,
            height,
            sequence,
        } = frame;
        if width == 0 || height == 0 {
            return;
        }
        self.texture = Some(VideoTexture::External(texture_id));
        if sequence == self.last_external_sequence && self.frame.frames > 0 {
            return;
        }
        self.last_external_sequence = sequence;
        self.frame.width = width;
        self.frame.height = height;
        if let Some(info) = &mut self.video_info {
            info.actual.width = width;
            info.actual.height = height;
        }
        if self.frame.frames == 0 {
            log::info!("first external video frame displayed: {width}x{height}");
        }
        self.frame.frames = self.frame.frames.saturating_add(1);
        self.frame.fps = self.fps.tick(self.now);
    }

    fn upload_frame(&mut self, ctx: &Context, frame: VideoFrame) {
        let VideoFrame {
            width,
            height,
            rgb,
            sequence: _,
        } = frame;
        if width == 0 || height == 0 {
            return;
        }
        let expected = width as usize * height as usize * 3;
        if rgb.len() < expected {
            log::warn!("frame buffer too small: {} < {expected}", rgb.len());
            return;
        }
        let image = egui::ColorImage::from_rgb([width as usize, height as usize], &rgb[..expected]);
        match &mut self.texture {
            Some(VideoTexture::Cpu(texture))
                if texture.resolution() == [width as usize, height as usize] =>
            {
                texture.set(image, TextureOptions::LINEAR);
            }
            _ => {
                self.texture = Some(VideoTexture::Cpu(ctx.load_texture(
                    "kvm-video",
                    image,
                    TextureOptions::LINEAR,
                )));
            }
        }
        self.frame.width = width;
        self.frame.height = height;
        if self.frame.frames == 0 {
            // One line per session: tells "capture path works" from "never delivered a frame".
            log::info!("first video frame displayed: {width}x{height}");
        }
        self.frame.frames = self.frame.frames.saturating_add(1);
        self.frame.fps = self.fps.tick(self.now);
        // No repaint request: the backend already woke us, and an extra paint flashes black.
    }

    /// Differs from `egui_wants_keyboard_input()`: a stray-Tab focus must not steal input.
    fn needs_local_input(&self, ctx: &Context) -> bool {
        self.dialog.blocks_input() || ctx.text_edit_focused() || egui::Popup::is_any_open(ctx)
    }

    fn target_phase(&self, ctx: &Context) -> ControlPhase {
        if !self.control_enabled {
            return ControlPhase::Off;
        }
        if !self.hid_state.is_ready() {
            return ControlPhase::Paused(PauseReason::DeviceError);
        }
        // Relative mode needs no video rectangle, enabling blind control.
        if !self.video_state.is_ready() && self.effective_mouse_mode() != MouseMode::Relative {
            return ControlPhase::Paused(PauseReason::NoVideo);
        }
        if self.task.shows_progress() {
            return ControlPhase::Paused(PauseReason::Task);
        }
        if self.needs_local_input(ctx) {
            return ControlPhase::Paused(PauseReason::LocalInput);
        }
        if !ctx.input(|input| input.focused) {
            return ControlPhase::Paused(PauseReason::FocusLost);
        }
        ControlPhase::Live
    }

    /// Resolves the requested mode against the current topology.
    pub(crate) fn effective_mouse_mode(&self) -> MouseMode {
        if self.mouse_config_unsupported {
            // Old firmware ignores relative commands; never claim it works.
            return MouseMode::Absolute;
        }
        let firmware_relative = self
            .mouse_status
            .is_some_and(|status| status.relative_active());
        let mode = self.config.control.mouse_mode.resolve(firmware_relative);
        match (mode, self.mouse_status) {
            (MouseMode::Relative, Some(status)) if !status.supports_relative() => {
                MouseMode::Absolute
            }
            (MouseMode::Absolute, Some(status)) if !status.supports_absolute() => {
                MouseMode::Relative
            }
            _ => mode,
        }
    }

    pub(crate) fn relative_pointer(&self) -> bool {
        self.effective_mouse_mode() == MouseMode::Relative
    }

    /// Releases both pointers when the effective device changes, so no button sticks.
    fn sync_mouse_mode(&mut self) {
        let effective = self.effective_mouse_mode();
        if self.mouse_mode_applied == Some(effective) {
            return;
        }
        let previous = self.mouse_mode_applied.replace(effective);
        let was_live = self.control.is_live();
        self.mouse_mode_changed = true;
        let released_absolute = self.mouse.release_all();
        let released_relative = std::mem::take(&mut self.relative_buttons) != 0;
        self.relative.reset();
        self.wheel.reset();
        let mut payloads = Vec::new();
        if released_absolute {
            payloads.push(self.mouse.release_payload());
        }
        // Clear the other pointer in case its button was held.
        if released_relative || was_live {
            payloads.push(kvm_core::protocol::neutral_relative_mouse());
        }
        self.send_payloads(payloads);
        if previous.is_some() && self.config.control.mouse_mode == MouseModePref::Auto {
            match effective {
                MouseMode::Relative => self.toast(
                    Tone::Accent,
                    self.t(
                        "Target uses the Boot mouse protocol: relative pointer enabled. The \
                         local cursor is locked while controlling; press F12 to release it.",
                    ),
                ),
                MouseMode::Absolute => self.toast(
                    Tone::Success,
                    self.t("Target uses the Report protocol: absolute pointer enabled."),
                ),
            }
        }
        log::info!("mouse mode: {effective:?}");
    }

    /// Locks and hides the local cursor only while relative control is live.
    fn sync_cursor_capture(&mut self, ctx: &Context) {
        let capture = self.control.is_live() && self.effective_mouse_mode() == MouseMode::Relative;
        if capture == self.cursor_captured {
            return;
        }
        self.cursor_captured = capture;
        if capture {
            // Locked clips the pointer to one point and still delivers raw `MouseMoved`.
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(egui::CursorGrab::Locked));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
            self.backend.send(PlatformCommand::SetCursorLock(true));
            log::info!("relative pointer captured the local cursor");
        } else {
            self.cursor_lock_needs_gesture = false;
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(egui::CursorGrab::None));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
            self.backend.send(PlatformCommand::SetCursorLock(false));
            log::info!("local cursor released");
        }
    }

    fn sync_control(&mut self, ctx: &Context) {
        let next = self.target_phase(ctx);
        self.sync_keyboard_capture(next.is_live());
        if next == self.control {
            if next.is_live() {
                // No local focus may survive while the remote owns the keyboard.
                surrender_local_focus(ctx);
                if self.lock_sync_pending {
                    self.try_sync_lock_keys();
                }
            }
            return;
        }
        let was_live = self.control.is_live();
        self.control = next;
        if !next.is_live() {
            self.lock_sync_pending = false;
        }
        if was_live || next.is_live() {
            // Leaving control releases everything; entering it starts neutral.
            let released_keys = self.keyboard.release_all();
            let released_buttons = self.mouse.release_all();
            let released_relative = std::mem::take(&mut self.relative_buttons) != 0;
            self.relative.reset();
            self.physical_modifiers = 0;
            self.wheel.reset();
            let mut payloads = Vec::new();
            if released_keys || next.is_live() {
                payloads.push(self.keyboard.payload());
            }
            if released_buttons {
                payloads.push(self.mouse.release_payload());
            }
            // Neutral is harmless when entering and required when leaving.
            if released_relative || was_live {
                payloads.push(kvm_core::protocol::neutral_relative_mouse());
            }
            if next.is_live() {
                // Drop leftover focus so a forwarded `Tab` cannot make `Space` click a button.
                surrender_local_focus(ctx);
                // Adopt held modifiers: keys pressed before control started cannot be replayed.
                let current = ctx.input(|input| input::modifier_mask(&input.modifiers));
                if current != 0 && self.keyboard.set_modifiers(current) {
                    payloads.push(self.keyboard.payload());
                }
                if self.config.control.sync_lock_keys_on_control {
                    self.lock_sync_pending = true;
                    if self.led.is_none() {
                        self.refresh_leds();
                    }
                }
            }
            self.send_payloads(payloads);
            if next.is_live() {
                log::info!("remote control live");
                self.try_sync_lock_keys();
            } else {
                log::info!("remote control paused: {}", next.label(Lang::ENGLISH));
            }
        }
    }

    /// Synchronizes target Caps Lock and Num Lock with the local host once per live entry.
    fn try_sync_lock_keys(&mut self) {
        if !self.lock_sync_pending
            || !self.config.control.sync_lock_keys_on_control
            || !self.control.is_live()
            || !self.hid_state.is_ready()
            || self.task.running
        {
            return;
        }
        // Defer while a modifier/key is still held (for example Alt during Alt+Tab).
        if !self.keyboard.is_neutral() {
            return;
        }
        let Some(target) = self.led else {
            return;
        };
        self.lock_sync_pending = false;
        let Some(host) = self.backend.host_lock_state() else {
            return;
        };
        if let Some(plan) = SendPlan::sync_lock_keys(host, target) {
            log::info!(
                "auto-syncing lock keys (host={:#04x}, target={:#04x})",
                host.raw(),
                target.raw()
            );
            self.run_plan(plan);
        }
    }

    /// The hook is only safe while every key is meant for the target.
    fn sync_keyboard_capture(&mut self, live: bool) {
        if live == self.keyboard_capture {
            return;
        }
        self.keyboard_capture = live;
        self.backend.send(PlatformCommand::SetKeyboardCapture(live));
    }

    fn handle_input(&mut self, ctx: &Context) {
        let events = ctx.input(|input| input.events.clone());
        let release_key = self.config.control.release_key.physical_key();
        // A task owns the keyboard even when it has no progress UI.
        let mut live = self.control.is_live() && !self.task.running;
        let relative = self.relative_pointer();
        let local_text_focus = ctx.text_edit_focused();
        let mut payloads: Vec<Payload> = Vec::new();
        // Key/text events owned here must not reach local widgets like the toolbar.
        let mut consumed = vec![false; events.len()];
        // Slot of the newest pointer move; only its final position needs to reach the target.
        let mut move_slot: Option<usize> = None;
        // Modifier families with a physical key event; egui-winit sends the snapshot first.
        let mut physical_families = 0u8;
        for event in &events {
            if let egui::Event::Key {
                key, physical_key, ..
            } = event
            {
                if let Some(physical) = resolve_physical_key(*physical_key, *key) {
                    if let Some(bit) = physical.modifier_bit() {
                        physical_families |= input::modifier_family(bit);
                    }
                }
            }
        }

        if !live && local_text_focus {
            // eframe's clipboard shortcuts are off so Ctrl+X/C/V reach the target; redo locally.
            self.inject_local_clipboard(ctx, &events);
        }

        // Ordered pass: keeps `ModifiersChanged` before its keys, so nothing is reordered.
        for (index, event) in events.iter().enumerate() {
            match event {
                egui::Event::ModifiersChanged(modifiers) => {
                    if !live {
                        continue;
                    }
                    move_slot = None;
                    let snapshot = input::modifier_mask(modifiers);
                    let target = input::reconcile_modifiers(
                        self.physical_modifiers,
                        snapshot,
                        physical_families,
                    );
                    if self.keyboard.set_modifiers(target) {
                        payloads.push(self.keyboard.payload());
                    }
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    ..
                } => {
                    if live {
                        consumed[index] = true;
                    }
                    let Some(physical) = resolve_physical_key(*physical_key, *key) else {
                        continue;
                    };

                    // Local shortcuts that work regardless of control state.
                    if *pressed && !*repeat {
                        // F11 goes to the target while live (BIOS menus); else it toggles full screen.
                        if physical == PhysicalKey::F11 && !live && !self.dialog.is_open() {
                            self.toggle_fullscreen(ctx);
                            continue;
                        }
                        if Some(physical) == release_key && self.control_enabled {
                            self.stop_control();
                            live = false;
                            continue;
                        }
                    }

                    if !live {
                        continue;
                    }
                    move_slot = None;
                    if let Some(bit) = physical.modifier_bit() {
                        // Physical events carry the exact side; the snapshot is reconciled apart.
                        if *pressed {
                            if *repeat {
                                continue;
                            }
                            self.physical_modifiers |= bit;
                            if self.keyboard.press(physical) == KeyOutcome::Changed {
                                payloads.push(self.keyboard.payload());
                            }
                        } else {
                            self.physical_modifiers &= !bit;
                            if self.keyboard.release(physical).payload_changed() {
                                payloads.push(self.keyboard.payload());
                            }
                        }
                        continue;
                    }
                    if *pressed {
                        if *repeat && self.config.control.ignore_auto_repeat {
                            continue;
                        }
                        match self.keyboard.press(physical) {
                            KeyOutcome::Changed => payloads.push(self.keyboard.payload()),
                            KeyOutcome::RejectedFull => self.toast(
                                Tone::Warning,
                                self.t("Six keys are already held; the new key was not sent"),
                            ),
                            _ => {}
                        }
                    } else if self.keyboard.release(physical).payload_changed() {
                        payloads.push(self.keyboard.payload());
                        if matches!(
                            physical,
                            PhysicalKey::CapsLock | PhysicalKey::NumLock | PhysicalKey::ScrollLock
                        ) {
                            self.schedule_led_refresh(LED_LOCK_KEY_DELAY);
                        }
                    }
                }
                egui::Event::Text(_) | egui::Event::Ime(_) => {
                    // Typed text and IME belong to the remote while control is live.
                    if live {
                        consumed[index] = true;
                    }
                }
                egui::Event::PointerMoved(position) => {
                    // Do not map the locked cursor position to an absolute jump.
                    if !live || relative || self.mouse_mode_changed {
                        continue;
                    }
                    // Held buttons keep tracking outside the picture; a plain hover does not.
                    let mapped = if self.mouse.buttons() != 0 {
                        self.map_pointer_clamped(*position)
                    } else {
                        self.map_pointer(*position)
                    };
                    if let Some((x, y)) = mapped {
                        if self.mouse.set_position(x, y) {
                            push_mouse_move(&mut payloads, self.mouse.payload(), &mut move_slot);
                        }
                    }
                }
                egui::Event::MouseMoved(delta) => {
                    if !live || !relative {
                        continue;
                    }
                    move_slot = None;
                    let sensitivity = self.config.control.relative_sensitivity;
                    let mut steps = Vec::new();
                    self.relative
                        .push(delta.x * sensitivity, delta.y * sensitivity, &mut steps);
                    for (dx, dy) in steps {
                        payloads.push(protocol::relative_mouse_report(
                            self.relative_buttons,
                            dx,
                            dy,
                            0,
                        ));
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    if !live {
                        continue;
                    }
                    let Some(button) = mouse_button(*button) else {
                        continue;
                    };
                    move_slot = None;
                    if relative {
                        if self.cursor_lock_needs_gesture {
                            continue;
                        }
                        // Every click belongs to the target while captured.
                        if !self.cursor_captured && !self.pointer_on_video(*pos) {
                            continue;
                        }
                        if *pressed {
                            if self.relative_buttons & button.bit() != 0 {
                                continue;
                            }
                            self.relative_buttons |= button.bit();
                        } else {
                            if self.relative_buttons & button.bit() == 0 {
                                continue;
                            }
                            self.relative_buttons &= !button.bit();
                        }
                        payloads.push(protocol::relative_mouse_report(
                            self.relative_buttons,
                            0,
                            0,
                            0,
                        ));
                        continue;
                    }
                    if *pressed {
                        // A press on the toolbar, panel, popup or letterbox bars is a local click.
                        if !self.pointer_on_video(*pos) {
                            continue;
                        }
                        let Some((x, y)) = self.map_pointer(*pos) else {
                            continue;
                        };
                        self.mouse.set_position(x, y);
                        if self.mouse.press(button) {
                            payloads.push(self.mouse.payload());
                        }
                    } else {
                        // Releases always forward for a button we think is held, even outside.
                        if self.mouse.buttons() & button.bit() == 0 {
                            continue;
                        }
                        if let Some((x, y)) = self.map_pointer_clamped(*pos) {
                            self.mouse.set_position(x, y);
                        }
                        if self.mouse.release(button) {
                            payloads.push(self.mouse.payload());
                        }
                    }
                }
                egui::Event::MouseWheel { .. } => {
                    if !live {
                        continue;
                    }
                    // Relative mode has no picture rectangle; forward the wheel.
                    if !relative {
                        let on_video = ctx
                            .input(|input| input.pointer.hover_pos())
                            .map(|pos| self.pointer_on_video(pos))
                            .unwrap_or(false);
                        if !on_video {
                            continue;
                        }
                    }
                    move_slot = None;
                    let Some(steps) = input::wheel_steps(event) else {
                        continue;
                    };
                    if relative {
                        let mut wheel = self.wheel.push_steps(steps);
                        // Split a large wheel span into 8-bit steps.
                        while wheel != 0 {
                            payloads.push(protocol::relative_mouse_report(
                                self.relative_buttons,
                                0,
                                0,
                                wheel,
                            ));
                            wheel = self.wheel.push_steps(0.0);
                        }
                    } else {
                        let whole = self.wheel.push_steps(steps);
                        if whole != 0 {
                            payloads.push(self.mouse.payload_with_wheel(whole));
                        }
                    }
                }
                egui::Event::WindowFocused(false) if self.config.control.release_on_focus_loss => {
                    move_slot = None;
                    let mut release = Vec::new();
                    if self.keyboard.release_all() {
                        release.push(self.keyboard.payload());
                    }
                    if self.mouse.release_all() {
                        release.push(self.mouse.release_payload());
                    }
                    if std::mem::take(&mut self.relative_buttons) != 0 {
                        release.push(kvm_core::protocol::neutral_relative_mouse());
                    }
                    self.relative.reset();
                    self.physical_modifiers = 0;
                    payloads.extend(release);
                }
                _ => {}
            }
        }

        if consumed.iter().any(|event| *event) {
            // Strip forwarded keys from the local list, including a stop mid-frame.
            ctx.input_mut(|input| {
                let mut index = 0;
                input.events.retain(|_| {
                    let keep = !consumed.get(index).copied().unwrap_or(false);
                    index += 1;
                    keep
                });
            });
        }

        self.send_payloads(payloads);
        self.mouse_mode_changed = false;
        // The release key and focus loss can end control mid-frame; apply it now.
        self.sync_control(ctx);
    }

    /// Reinjects copy/cut/paste for a focused local field while eframe's translation is off.
    fn inject_local_clipboard(&mut self, ctx: &Context, events: &[egui::Event]) {
        use crate::input::LocalClipboardAction;
        let mut injected = Vec::new();
        for event in events {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            match input::local_clipboard_action(*key, modifiers) {
                Some(LocalClipboardAction::Copy) => injected.push(egui::Event::Copy),
                Some(LocalClipboardAction::Cut) => injected.push(egui::Event::Cut),
                Some(LocalClipboardAction::Paste) if !self.local_paste_pending => {
                    self.local_paste_pending = true;
                    self.backend.send(PlatformCommand::ReadClipboard);
                }
                _ => {}
            }
        }
        if !injected.is_empty() {
            ctx.input_mut(|input| input.events.extend(injected));
        }
    }

    fn pointer_on_video(&self, position: egui::Pos2) -> bool {
        self.content_rect.is_positive() && self.content_rect.contains(position)
    }

    fn map_pointer(&self, position: egui::Pos2) -> Option<(u16, u16)> {
        if !self.content_rect.is_positive() {
            return None;
        }
        let content = self.content_rect_kvm();
        geometry::remote_position((position.x, position.y), content, self.config.video.display)
    }

    fn map_pointer_clamped(&self, position: egui::Pos2) -> Option<(u16, u16)> {
        if !self.content_rect.is_positive() {
            return None;
        }
        geometry::remote_position_clamped((position.x, position.y), self.content_rect_kvm())
    }

    fn content_rect_kvm(&self) -> geometry::Rect {
        geometry::Rect::new(
            self.content_rect.min.x,
            self.content_rect.min.y,
            self.content_rect.width(),
            self.content_rect.height(),
        )
    }

    /// Shrinks the default 1080p window once on the first frame; stays in logical points.
    fn fit_window_once(&mut self, ctx: &Context) {
        if self.window_fitted {
            return;
        }
        if !self.capabilities.window_resize {
            self.window_fitted = true;
            return;
        }
        let Some(monitor) = ctx.input(|input| input.viewport().monitor_size) else {
            return;
        };
        if monitor.x <= 0.0 || monitor.y <= 0.0 {
            return;
        }
        let Some(inner) = ctx.input(|input| input.viewport().inner_rect.map(|rect| rect.size()))
        else {
            return;
        };
        self.window_fitted = true;
        log::debug!("window inner={inner:?} monitor={monitor:?} (logical points)");
        if let Some(target) = window_fit_target(inner, monitor) {
            log::info!("resizing window to {target:?} (monitor {monitor:?})");
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(target));
        }
    }

    pub(crate) fn connect_video(&mut self, device: VideoDevice) {
        self.config.video.device_name = Some(device.name.clone());
        self.config.video.device_index = Some(device.index);
        self.video_state = LinkState::Connecting;
        self.backend.send(PlatformCommand::ConnectVideo {
            device,
            mode: self.requested_mode(),
            format: self.config.video.format,
        });
    }

    pub(crate) fn disconnect_video(&mut self) {
        if self.recording.active || self.recording.pending {
            self.stop_recording();
        }
        self.backend.send(PlatformCommand::DisconnectVideo);
        self.video_state = LinkState::Disconnected;
        self.video_info = None;
        self.texture = None;
        self.last_external_sequence = 0;
        self.control_enabled = false;
        if self.audio_requested || self.audio_state.active {
            self.set_audio_enabled(false);
        }
    }

    pub(crate) fn refresh_devices(&mut self) {
        self.backend.send(PlatformCommand::RefreshVideoDevices);
        if self.capabilities.audio_monitoring {
            self.backend.send(PlatformCommand::RefreshAudioDevices);
        }
    }

    pub(crate) fn refresh_audio_devices(&mut self) {
        if self.capabilities.audio_monitoring {
            self.backend.send(PlatformCommand::RefreshAudioDevices);
        }
    }

    pub(crate) fn preferred_audio_device_index(&self) -> Option<u32> {
        let name = self.config.audio.device_name.as_deref()?;
        self.audio_devices
            .iter()
            .find(|device| device.name == name)
            .map(|device| device.index)
    }

    pub(crate) fn set_audio_enabled(&mut self, enabled: bool) {
        if !self.capabilities.audio_monitoring {
            return;
        }
        self.audio_requested = enabled;
        self.backend.send(PlatformCommand::SetAudioMonitor {
            enabled,
            device_index: enabled
                .then(|| self.preferred_audio_device_index())
                .flatten(),
            volume: self.config.audio.volume.clamp(0.0, 1.0),
        });
    }

    pub(crate) fn toggle_audio_monitor(&mut self) {
        let next = !(self.audio_state.active || self.audio_requested);
        self.set_audio_enabled(next);
    }

    pub(crate) fn select_audio_device(&mut self, device_name: Option<String>) {
        self.config.audio.device_name = device_name;
        self.save_config();
        if self.audio_state.active || self.audio_requested {
            self.set_audio_enabled(true);
        }
    }

    pub(crate) fn sync_audio_settings(&mut self) {
        if self.capabilities.audio_monitoring && (self.audio_state.active || self.audio_requested) {
            self.set_audio_enabled(true);
        }
    }

    pub(crate) fn request_cursor_lock(&mut self) {
        self.backend.send(PlatformCommand::SetCursorLock(true));
    }

    pub(crate) fn reconnect_hid(&mut self) {
        if self.capabilities.hid_user_gesture {
            self.backend.send(PlatformCommand::ConnectHidInteractive);
        } else {
            self.backend.send(PlatformCommand::DisconnectHid);
            self.backend.send(PlatformCommand::ConnectHid);
        }
        self.hid_state = LinkState::Connecting;
    }

    pub(crate) fn start_control(&mut self) {
        self.control_enabled = true;
        self.refresh_leds();
        self.refresh_mouse_config();
    }

    pub(crate) fn stop_control(&mut self) {
        self.control_enabled = false;
    }

    pub(crate) fn toggle_fullscreen(&mut self, ctx: &Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
        self.backend
            .send(PlatformCommand::SetFullscreen(self.fullscreen));
    }

    /// One captured pixel per logical point; avoids fractional-scale blur.
    pub(crate) fn fit_window_to_video(&mut self, ctx: &Context) {
        let Some(info) = &self.video_info else {
            self.toast(Tone::Warning, self.t("No video device is connected"));
            return;
        };
        let panel = self
            .config
            .interface
            .show_panel
            .then_some(self.config.interface.panel_width);
        let size = video_window_size(info.actual.width, info.actual.height, panel);
        log::info!("resizing window to the video size: {size:?}");
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }

    pub(crate) fn request_screenshot(&mut self) {
        self.request_screenshot_with(self.config.capture.screenshot_action);
    }

    pub(crate) fn request_screenshot_with(&mut self, action: ScreenshotAction) {
        if self.texture.is_none() {
            self.toast(Tone::Warning, self.t("No video frame to capture yet"));
            return;
        }
        if self.screenshot_pending {
            return;
        }
        self.screenshot_pending = true;
        let save_dir = self.config.capture.save_dir.clone();
        let target = match action {
            ScreenshotAction::QuickSave => ScreenshotTarget::QuickSave { save_dir },
            ScreenshotAction::CopyToClipboard => ScreenshotTarget::CopyToClipboard,
            ScreenshotAction::SaveAs => ScreenshotTarget::SaveAs { save_dir },
        };
        self.backend.send(PlatformCommand::Screenshot(target));
    }

    pub(crate) fn set_screenshot_action(&mut self, action: ScreenshotAction) {
        if self.config.capture.screenshot_action == action {
            return;
        }
        self.config.capture.screenshot_action = action;
        self.save_config();
    }

    pub(crate) fn pick_capture_directory(&mut self) {
        if self.capabilities.capture_directory {
            self.backend.send(PlatformCommand::PickCaptureDirectory);
        }
    }

    pub(crate) fn open_capture_directory(&mut self) {
        if self.capabilities.capture_directory {
            self.backend.send(PlatformCommand::OpenCaptureDirectory {
                save_dir: self.config.capture.save_dir.clone(),
            });
        }
    }

    pub(crate) fn toggle_recording(&mut self) {
        if self.recording.active {
            self.stop_recording();
        } else {
            self.start_recording();
        }
    }

    pub(crate) fn start_recording(&mut self) {
        if !self.capabilities.video_recording {
            return;
        }
        if !self.video_state.is_ready() || self.texture.is_none() {
            self.toast(Tone::Warning, self.t("No video frame to record yet"));
            return;
        }
        if self.recording.active || self.recording.pending {
            return;
        }
        self.recording.pending = true;
        self.backend.send(PlatformCommand::StartRecording {
            save_dir: self.config.capture.save_dir.clone(),
            include_audio: self.config.capture.record_audio,
            audio_device_index: self.preferred_audio_device_index(),
            format: self.config.capture.recording_format,
        });
    }

    pub(crate) fn stop_recording(&mut self) {
        if !self.recording.active && !self.recording.pending {
            return;
        }
        self.recording.pending = true;
        self.backend.send(PlatformCommand::StopRecording);
    }

    pub(crate) fn set_record_audio(&mut self, enabled: bool) {
        if self.config.capture.record_audio == enabled {
            return;
        }
        self.config.capture.record_audio = enabled;
        self.save_config();
    }

    pub(crate) fn set_recording_format(&mut self, format: RecordingFormatPref) {
        if self.config.capture.recording_format == format {
            return;
        }
        self.config.capture.recording_format = format;
        self.save_config();
    }

    /// Silent refresh; a failure keeps the last value and never toasts.
    fn refresh_leds(&mut self) {
        if !self.hid_state.is_ready() || self.led_query_pending {
            return;
        }
        self.led_query_pending = true;
        if self.led_poll_active() {
            self.led_polling = true;
            self.led_poll_next = Some(self.now + LED_POLL_INTERVAL);
        }
        self.backend
            .send(PlatformCommand::Query(ReplyKind::LedState));
    }

    fn schedule_led_refresh(&mut self, delay: f64) {
        let at = self.now + delay;
        if self.led_refresh_at.is_none_or(|current| at < current) {
            self.led_refresh_at = Some(at);
        }
    }

    fn led_poll_active(&self) -> bool {
        // The status bar always displays target NUM/CAPS/SCRL LEDs, so keep a low-frequency
        // fallback poll active even when the side panel is hidden (new firmware pushes actively).
        self.hid_state.is_ready()
    }

    fn usb_poll_active(&self) -> bool {
        self.config.interface.show_panel || matches!(self.dialog, Dialog::UsbSwitch { .. })
    }

    fn schedule_usb_refresh(&mut self, delay: f64) {
        let at = self.now + delay;
        if self.usb_refresh_at.is_none_or(|current| at < current) {
            self.usb_refresh_at = Some(at);
        }
    }

    /// Queries both cards silently; no dialog, no toast.
    fn query_state_in_background(&mut self) {
        self.refresh_leds();
        self.refresh_usb();
        self.refresh_mouse_config();
    }

    fn refresh_usb(&mut self) {
        if !self.hid_state.is_ready() || self.usb_query_pending || self.usb.busy {
            return;
        }
        self.usb_query_pending = true;
        self.backend
            .send(PlatformCommand::Query(ReplyKind::UsbSwitchStatus));
    }

    fn refresh_mouse_config(&mut self) {
        if !self.hid_state.is_ready() || self.mouse_query_pending {
            return;
        }
        self.mouse_query_pending = true;
        self.backend
            .send(PlatformCommand::Query(ReplyKind::MouseConfig));
    }

    /// The preference is client-side; the device is never re-enumerated for it.
    pub(crate) fn set_mouse_mode_pref(&mut self, pref: MouseModePref) {
        let effective = pref.resolve(
            self.mouse_status
                .is_some_and(|status| status.relative_active()),
        );
        if effective == MouseMode::Relative && self.mouse_config_unsupported {
            self.toast(
                Tone::Warning,
                self.t(
                    "This firmware has no relative mouse interface; update the firmware to use \
                     it",
                ),
            );
            return;
        }
        if let Some(status) = self.mouse_status {
            if effective == MouseMode::Relative && !status.supports_relative() {
                self.toast(
                    Tone::Warning,
                    self.t("The controlled mouse has no relative interface in this topology"),
                );
                return;
            }
            if effective == MouseMode::Absolute && !status.supports_absolute() {
                self.toast(
                    Tone::Warning,
                    self.t("The controlled mouse has no absolute interface in this topology"),
                );
                return;
            }
        }
        self.config.control.mouse_mode = pref;
        self.save_config();
    }

    /// Switches USB2 topology; USB1 stays connected.
    pub(crate) fn apply_mouse_topology(
        &mut self,
        topology: MouseTopology,
        flags: MouseConfigFlags,
    ) {
        if !self.hid_state.is_ready() {
            self.toast(
                Tone::Warning,
                self.t("Keyboard/mouse device is not connected"),
            );
            return;
        }
        if self.mouse_topology_busy {
            return;
        }
        self.mouse_topology_busy = true;
        self.mouse_config_requested = Some(topology);
        self.mouse_config_deadline = Some(self.now + MOUSE_CONFIG_TIMEOUT);
        self.mouse_refresh_at = Some(self.now + MOUSE_CONFIG_SETTLE);
        self.backend.send(PlatformCommand::SendPayloads(vec![
            protocol::set_mouse_config(topology, flags),
        ]));
        self.toast(
            Tone::Accent,
            self.lang().switching_usb(self.t(topology.label())),
        );
    }

    fn reset_status_queries(&mut self) {
        self.led_query_pending = false;
        self.usb_query_pending = false;
        self.mouse_query_pending = false;
        self.led_refresh_at = None;
        self.led_poll_next = None;
        self.lock_sync_pending = false;
        self.usb_refresh_at = None;
        self.usb_poll_next = None;
        self.usb_last_event_seq = None;
        self.usb_retry_attempt = 0;
        self.usb.busy = false;
        self.usb_requested = None;
        self.usb_request_deadline = None;
        self.mouse_refresh_at = None;
        self.mouse_config_failures = 0;
        self.mouse_config_unsupported = false;
        self.mouse_config_requested = None;
        self.mouse_config_deadline = None;
        self.mouse_topology_busy = false;
    }

    fn pause_status_queries(&mut self) {
        let interrupted = self.usb_requested.is_some();
        self.reset_status_queries();
        if interrupted {
            self.usb.error = Some(self.t("USB switch was not confirmed").to_string());
        }
    }

    fn service_queries(&mut self) {
        if !self.hid_state.is_ready() {
            return;
        }
        let poll = self.led_poll_active();
        if poll && !self.led_polling {
            self.led_polling = true;
            self.led_poll_next = Some(if self.led_query_pending {
                self.now + LED_POLL_INTERVAL
            } else {
                self.now
            });
        } else if !poll && self.led_polling {
            self.led_polling = false;
            self.led_poll_next = None;
        }
        if !self.led_query_pending
            && (self.led_refresh_at.is_some_and(|at| self.now >= at)
                || self.led_poll_next.is_some_and(|at| self.now >= at))
        {
            self.led_refresh_at = self.led_refresh_at.filter(|at| self.now < *at);
            self.refresh_leds();
        }
        if self.usb_poll_active() {
            if self.usb_poll_next.is_none() {
                self.usb_poll_next = Some(self.now + USB_POLL_INTERVAL);
            }
        } else {
            self.usb_poll_next = None;
        }
        if !self.usb_query_pending
            && !self.usb.busy
            && (self.usb_refresh_at.is_some_and(|at| self.now >= at)
                || self.usb_poll_next.is_some_and(|at| self.now >= at))
        {
            self.usb_refresh_at = self.usb_refresh_at.filter(|at| self.now < *at);
            if self.usb_poll_active() {
                self.usb_poll_next = Some(self.now + USB_POLL_INTERVAL);
            }
            self.refresh_usb();
        }
        if !self.mouse_query_pending && self.mouse_refresh_at.is_some_and(|at| self.now >= at) {
            self.mouse_refresh_at = None;
            self.refresh_mouse_config();
        }
        if self.mouse_topology_busy
            && self
                .mouse_config_deadline
                .is_some_and(|deadline| self.now >= deadline)
        {
            self.mouse_topology_busy = false;
            self.mouse_config_requested = None;
            self.mouse_config_deadline = None;
            self.toast(
                Tone::Warning,
                self.t("The mouse topology change was not confirmed"),
            );
        }
        if self.usb_requested.is_some()
            && self
                .usb_request_deadline
                .is_some_and(|deadline| self.now >= deadline)
        {
            self.usb_requested = None;
            self.usb_request_deadline = None;
            self.usb.busy = false;
            self.usb.error = Some(self.t("USB switch was not confirmed").to_string());
            self.toast(Tone::Warning, self.t("USB switch was not confirmed"));
        }
    }

    fn next_status_deadline(&self) -> Option<f64> {
        let led = if self.led_query_pending {
            None
        } else {
            [self.led_refresh_at, self.led_poll_next]
                .into_iter()
                .flatten()
                .min_by(f64::total_cmp)
        };
        let usb = if self.usb_query_pending || self.usb.busy {
            None
        } else {
            [self.usb_refresh_at, self.usb_poll_next]
                .into_iter()
                .flatten()
                .min_by(f64::total_cmp)
        };
        let mouse = if self.mouse_query_pending {
            None
        } else {
            self.mouse_refresh_at
        };
        let confirm = if self.usb_requested.is_some() {
            self.usb_request_deadline
        } else {
            None
        };
        let topology = if self.mouse_topology_busy {
            self.mouse_config_deadline
        } else {
            None
        };
        [led, usb, mouse, confirm, topology]
            .into_iter()
            .flatten()
            .min_by(f64::total_cmp)
    }

    pub(crate) fn open_usb_switch(&mut self) {
        if !self.hid_state.is_ready() {
            self.toast(
                Tone::Warning,
                self.t("Keyboard/mouse device is not connected"),
            );
            return;
        }
        self.dialog = Dialog::UsbSwitch {
            selected: self.usb.mode(),
        };
        self.usb_retry_attempt = 0;
        self.usb_refresh_at = None;
        self.refresh_usb();
    }

    pub(crate) fn open_led_dialog(&mut self) {
        self.dialog = Dialog::Leds;
        self.refresh_leds();
    }

    pub(crate) fn apply_usb_mode(&mut self, mode: UsbSwitchMode) {
        if self.usb.busy || self.usb.in_cooldown() {
            return;
        }
        if mode == UsbSwitchMode::Controlled && !self.usb.can_select_target() {
            let message = self
                .t("Target not connected; cannot switch to Target")
                .to_string();
            self.usb.error = Some(message.clone());
            self.toast(Tone::Warning, message);
            return;
        }
        self.usb.busy = true;
        self.usb.error = None;
        self.usb_requested = Some(mode);
        self.usb_request_deadline = Some(self.now + USB_CONFIRM_TIMEOUT);
        self.usb_refresh_at = None;
        self.backend.send(PlatformCommand::UsbSwitch(mode));
    }

    pub(crate) fn reboot_mcu(&mut self) {
        self.backend.send(PlatformCommand::McuReset);
        self.hid_state = LinkState::Connecting;
        self.control_enabled = false;
        self.toast(Tone::Warning, self.t("MCU reset requested; reconnecting…"));
    }

    pub(crate) fn run_plan(&mut self, plan: SendPlan) {
        if !self.hid_state.is_ready() {
            self.toast(
                Tone::Warning,
                self.t("Keyboard/mouse device is not connected"),
            );
            return;
        }
        if self.task.running {
            self.toast(Tone::Warning, self.t("Another input task is still running"));
            return;
        }
        let silent = matches!(plan.kind(), kvm_core::PlanKind::LockSync);
        let show_progress = !silent && plan.duration() >= TASK_PROGRESS_MIN_DURATION;
        // The task owns the keyboard: flush state first.
        let mut payloads = Vec::new();
        if self.keyboard.release_all() {
            payloads.push(self.keyboard.payload());
        }
        self.physical_modifiers = 0;
        self.send_payloads(payloads);
        let label = match plan.kind() {
            kvm_core::PlanKind::Text => self.lang().typing(plan.total_steps()),
            kvm_core::PlanKind::Chord | kvm_core::PlanKind::LockSync => {
                plan.description().to_string()
            }
        };
        self.task = TaskState {
            label,
            running: true,
            show_progress,
            silent,
            sent: 0,
            total: plan.total_steps(),
            last_message: None,
        };
        self.backend.send(PlatformCommand::RunPlan(Box::new(plan)));
    }

    pub(crate) fn cancel_task(&mut self) {
        if self.task.running {
            self.backend.send(PlatformCommand::CancelPlan);
        }
    }

    /// Implicit save (panel hidden, theme); the backend keeps an unparsable file intact.
    pub(crate) fn save_config(&mut self) {
        self.backend
            .send(PlatformCommand::SaveConfig(Box::new(self.config.clone())));
    }

    /// Explicit choice; may replace a corrupt or newer-version `config.json`.
    pub(crate) fn save_config_explicit(&mut self) {
        self.backend
            .send(PlatformCommand::SaveConfigExplicit(Box::new(
                self.config.clone(),
            )));
    }

    pub(crate) fn apply_theme(&mut self, ctx: &Context) {
        self.theme = Theme::new(self.config.interface.theme);
        theme::set_preference(ctx, self.config.interface.theme);
    }

    /// Switches the language immediately and persists it; an open settings draft follows.
    pub(crate) fn set_language(&mut self, language: LanguagePref) {
        if self.config.interface.language == language {
            return;
        }
        self.config.interface.language = language;
        if let Dialog::Settings(state) = &mut self.dialog {
            state.draft.interface.language = language;
        }
        self.save_config();
    }

    pub(crate) fn toggle_language(&mut self) {
        let next = match self.config.interface.language {
            LanguagePref::Chinese => LanguagePref::English,
            LanguagePref::English => LanguagePref::Chinese,
        };
        self.set_language(next);
    }

    pub(crate) fn backend_send(&mut self, command: PlatformCommand) {
        self.backend.send(command);
    }

    pub fn request_exit(&mut self) {
        self.exit_requested = true;
    }

    /// Open the settings dialog. Also used by the desktop shell's `--dialog` aid.
    pub fn open_settings(&mut self) {
        if let Some(device) = self.preferred_device() {
            let already_loaded =
                self.video_modes_device == Some(device.index) && !self.video_modes_pending;
            if !already_loaded {
                self.request_modes(device.index, device.name);
            }
        }
        self.dialog = Dialog::Settings(Box::new(crate::dialogs::SettingsState::new(&self.config)));
    }

    /// Populated on connect and picker change; a scan already in flight is not repeated.
    pub(crate) fn request_modes(&mut self, device_index: u32, device_name: String) {
        if self.video_modes_pending && self.video_modes_device == Some(device_index) {
            return;
        }
        self.video_modes_device = Some(device_index);
        self.video_modes.clear();
        self.video_modes_pending = true;
        self.backend.send(PlatformCommand::ListVideoModes {
            device_index,
            device_name,
        });
    }

    /// Open the text task dialog, restoring the previous draft.
    pub fn open_text_input(&mut self) {
        let mut state = crate::dialogs::TextInputState::default();
        if !self.text_draft.is_empty() {
            state.set_text(self.text_draft.clone());
        }
        self.dialog = Dialog::TextInput(Box::new(state));
        self.refresh_leds();
    }

    pub fn open_custom_chord(&mut self) {
        self.dialog = Dialog::CustomChord(Box::default());
    }

    fn after_frame(&mut self, ctx: &Context) {
        // Frames wake us via the event bus; repainting at refresh rate flashed the client black.
        if self.video_state.is_ready() && self.texture.is_some() {
            // Slow fallback tick, in case a backend queues a frame without waking us.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.task.shows_progress() || !self.toasts.is_empty() || self.recording.active {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if let Some(at) = self.next_status_deadline() {
            ctx.request_repaint_after(Duration::from_secs_f64((at - self.now).max(0.0)));
        }
        if self.exit_requested {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    pub(crate) fn prune_toasts(&mut self) {
        let now = self.now;
        self.toasts.retain(|toast| !toast.is_expired(now));
    }
}

/// Called while remote control is live so stale focus cannot click a local button.
fn surrender_local_focus(ctx: &Context) {
    if let Some(focused) = ctx.memory(|memory| memory.focused()) {
        ctx.memory_mut(|memory| memory.surrender_focus(focused));
    }
}

/// Keeps only the newest move per frame so a 1000 Hz mouse cannot flood the writer queue.
fn push_mouse_move(payloads: &mut Vec<Payload>, payload: Payload, slot: &mut Option<usize>) {
    if let Some(index) = *slot {
        if index + 1 == payloads.len() && payloads[index].is_mouse_move() {
            payloads[index] = payload;
            return;
        }
    }
    payloads.push(payload);
    *slot = Some(payloads.len() - 1);
}

/// Height of the top toolbar; must match `views::draw_toolbar`.
const TOOLBAR_HEIGHT: f32 = 60.0;
/// Height of the bottom status bar; must match `views::draw_status_bar`.
const STATUS_BAR_HEIGHT: f32 = 40.0;
/// Margin of the central video panel; must match `views::draw_video`.
const VIDEO_MARGIN: f32 = 12.0;
/// Bezel painted around the picture; must match `views::draw_video`.
const VIDEO_BEZEL: f32 = 10.0;

/// Window size for a `width`x`height` capture at one point per pixel; `panel_width` is optional.
fn video_window_size(width: u32, height: u32, panel_width: Option<f32>) -> egui::Vec2 {
    let horizontal = panel_width.unwrap_or(0.0) + 2.0 * (VIDEO_MARGIN + VIDEO_BEZEL);
    let vertical = TOOLBAR_HEIGHT + STATUS_BAR_HEIGHT + 2.0 * (VIDEO_MARGIN + VIDEO_BEZEL);
    egui::vec2(width as f32 + horizontal, height as f32 + vertical)
}

/// Clamps `inner` into `monitor` (both logical points); `None` when it already fits.
fn window_fit_target(inner: egui::Vec2, monitor: egui::Vec2) -> Option<egui::Vec2> {
    // Must match `with_min_inner_size` in `kvm-desktop/src/main.rs`.
    const MIN_WIDTH: f32 = 980.0;
    const MIN_HEIGHT: f32 = 620.0;
    let max_width = (monitor.x - 24.0).max(MIN_WIDTH);
    let max_height = (monitor.y - 104.0).max(MIN_HEIGHT);
    if inner.x <= max_width && inner.y <= max_height {
        return None;
    }
    Some(egui::vec2(
        max_width.min(inner.x).max(MIN_WIDTH),
        max_height.min(inner.y).max(MIN_HEIGHT),
    ))
}

fn mouse_button(button: egui::PointerButton) -> Option<MouseButton> {
    match button {
        egui::PointerButton::Primary => Some(MouseButton::Left),
        egui::PointerButton::Secondary => Some(MouseButton::Right),
        egui::PointerButton::Middle => Some(MouseButton::Middle),
        egui::PointerButton::Extra1 => Some(MouseButton::Back),
        egui::PointerButton::Extra2 => Some(MouseButton::Forward),
    }
}

fn resolve_physical_key(physical_key: Option<egui::Key>, key: egui::Key) -> Option<PhysicalKey> {
    physical_key
        .and_then(input::physical_key)
        .or_else(|| input::physical_key(key))
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    use crate::commands::{CapturedKey, NullBackend};
    use crate::state::{VideoDevice, VideoInfo, VideoMode};
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

    /// Drives the real interface against a fake backend, one frame at a time.
    struct Harness {
        ctx: egui::Context,
        app: KvmApp,
        screen: Rect,
        time: f64,
    }

    impl Harness {
        fn new() -> Self {
            let mut app = KvmApp::new(kvm_core::Config::default(), Box::new(NullBackend::new()));
            app.window_fitted = true;
            Self {
                ctx: egui::Context::default(),
                app,
                screen: Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)),
                time: 0.0,
            }
        }

        fn backend(&mut self) -> &mut NullBackend {
            self.app
                .backend
                .as_any_mut()
                .and_then(|any| any.downcast_mut::<NullBackend>())
                .expect("null backend")
        }

        fn commands(&mut self) -> Vec<PlatformCommand> {
            std::mem::take(&mut self.backend().commands)
        }

        fn push(&mut self, event: PlatformEvent) {
            self.backend().push(event);
        }

        fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
            let ctx = self.ctx.clone();
            let screen = self.screen;
            let mut input = RawInput {
                screen_rect: Some(screen),
                focused: true,
                time: Some(self.time),
                events,
                ..Default::default()
            };
            self.app.inject_captured_keys(&mut input);
            self.time += 1.0 / 60.0;
            let mut output = ctx.run_ui(input, |ui| self.app.ui(ui));
            // Nothing renders here, but the deltas still have to be consumed.
            output.textures_delta.clear();
            output
        }

        fn push_frame(&mut self) {
            self.backend().frame = Some(VideoFrame {
                width: 4,
                height: 4,
                rgb: vec![0x80; 4 * 4 * 3].into(),
                sequence: 1,
            });
        }

        fn make_ready(&mut self) {
            self.push(PlatformEvent::HidChanged(LinkState::Ready));
            self.push(PlatformEvent::VideoChanged {
                state: LinkState::Ready,
                info: Some(VideoInfo {
                    device: "Test Capture".to_string(),
                    actual: VideoMode::new(1280, 720, 30),
                    format: "MJPEG".to_string(),
                }),
            });
            self.frame(Vec::new());
            self.push(PlatformEvent::Reply(Reply::LedState(
                kvm_core::protocol::LedState::from_raw(0),
            )));
            self.push(PlatformEvent::Reply(Reply::UsbSwitch(
                kvm_core::protocol::UsbSwitchStatus {
                    power: true,
                    select: false,
                    enable: false,
                    master_power: true,
                    slave_power: false,
                    slave_vbus_present: true,
                    busy: false,
                    cooldown: false,
                    target_mode: UsbSwitchMode::Controller,
                    phase: kvm_core::UsbSwitchPhase::Idle,
                    last_error: UsbSwitchError::None,
                    event_seq: 1,
                },
            )));
            self.frame(Vec::new());
            self.frame(Vec::new());
            let _ = self.commands();
        }

        fn sent(&mut self) -> Vec<Payload> {
            let mut payloads = Vec::new();
            for command in self.commands() {
                if let PlatformCommand::SendPayloads(list) = command {
                    payloads.extend(list);
                }
            }
            payloads
        }

        fn sent_keyboards(&mut self) -> Vec<Payload> {
            self.sent()
                .into_iter()
                .filter(|payload| payload.command() == kvm_core::protocol::command::KEYBOARD)
                .collect()
        }

        fn sent_mouse(&mut self) -> Vec<Payload> {
            self.sent()
                .into_iter()
                .filter(|payload| payload.command() == kvm_core::protocol::command::MOUSE)
                .collect()
        }

        fn sent_relative_mouse(&mut self) -> Vec<Payload> {
            self.sent()
                .into_iter()
                .filter(|payload| payload.command() == kvm_core::protocol::command::MOUSE_REL)
                .collect()
        }

        fn push_mouse_status(
            &mut self,
            topology: MouseTopology,
            mouse_protocol: kvm_core::HidProtocol,
        ) {
            self.push(PlatformEvent::Reply(Reply::MouseConfig(
                MouseConfigStatus {
                    topology,
                    flags: MouseConfigFlags::default(),
                    mouse_protocol,
                    keyboard_protocol: kvm_core::HidProtocol::Report,
                    configured: true,
                },
            )));
        }

        fn click(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }]);
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    fn key_event(key: Key, pressed: bool) -> Event {
        key_event_with(key, pressed, Modifiers::NONE)
    }

    fn key_event_with(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn startup_requests_devices_and_the_control_interface() {
        let mut harness = Harness::new();
        harness.app.start();
        harness.frame(Vec::new());
        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::RefreshVideoDevices)),
            "video enumeration was not requested"
        );
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::ConnectHid)),
            "HID was not requested"
        );
    }

    #[test]
    fn the_empty_state_button_receives_the_click() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        let _ = harness.commands();

        // The button sits 66 points below the video centre; with no devices it re-enumerates.
        let button = harness.app.video_rect.center() + Vec2::new(0.0, 66.0);
        harness.click(button);

        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::RefreshVideoDevices)),
            "the click on 'Choose capture device' was swallowed: {commands:?}"
        );
    }

    #[test]
    fn opening_a_video_device_reads_its_modes_without_a_scan_button() {
        let mut harness = Harness::new();
        let device = VideoDevice::new(2, "USB Video");
        harness.push(PlatformEvent::VideoDevices(vec![device.clone()]));
        harness.frame(Vec::new());
        let _ = harness.commands();

        harness.app.connect_video(device);
        harness.frame(Vec::new());
        assert!(
            harness
                .commands()
                .iter()
                .any(|command| matches!(command, PlatformCommand::ConnectVideo { .. })),
            "the connect command was not queued"
        );

        // The backend reports the open device; the app must request its modes on its own.
        harness.push(PlatformEvent::VideoChanged {
            state: LinkState::Ready,
            info: Some(VideoInfo {
                device: "USB Video".to_string(),
                actual: VideoMode::new(1920, 1080, 30),
                format: "MJPEG".to_string(),
            }),
        });
        harness.frame(Vec::new());

        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::ListVideoModes { device_index, device_name }
                    if *device_index == 2 && device_name == "USB Video"
            )),
            "the mode list was not requested after the video connected: {commands:?}"
        );
        assert!(harness.app.video_modes_pending);
    }

    #[test]
    fn a_stale_mode_list_does_not_replace_the_current_devices_modes() {
        let mut harness = Harness::new();
        harness.app.request_modes(2, "USB Video".to_string());
        let _ = harness.commands();

        // A late answer from an older selection must be ignored.
        harness.push(PlatformEvent::VideoModes {
            device_index: 0,
            device_name: "Other Capture".to_string(),
            modes: vec![VideoMode::new(640, 480, 30)],
        });
        harness.frame(Vec::new());
        assert!(harness.app.video_modes.is_empty());
        assert!(harness.app.video_modes_pending);

        harness.push(PlatformEvent::VideoModes {
            device_index: 2,
            device_name: "USB Video".to_string(),
            modes: vec![VideoMode::new(1920, 1080, 30)],
        });
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.video_modes,
            vec![VideoMode::new(1920, 1080, 30)]
        );
        assert!(!harness.app.video_modes_pending);
    }

    #[test]
    fn settings_reads_modes_when_the_device_list_arrives_late() {
        let mut harness = Harness::new();
        // Opening the dialog before the first enumeration has nothing to scan yet.
        harness.app.open_settings();
        harness.frame(Vec::new());
        let _ = harness.commands();
        assert!(harness.app.video_modes_device.is_none());

        harness.push(PlatformEvent::VideoDevices(vec![VideoDevice::new(
            3,
            "USB Video",
        )]));
        harness.frame(Vec::new());

        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::ListVideoModes { device_index, device_name }
                    if *device_index == 3 && device_name == "USB Video"
            )),
            "the modes were not read once the device list arrived: {commands:?}"
        );
    }

    #[test]
    fn connecting_both_links_starts_control_and_primes_neutral_reports() {
        let mut harness = Harness::new();
        harness.make_ready();
        assert_eq!(harness.app.control, ControlPhase::Live);
        assert_eq!(harness.app.hid_state, LinkState::Ready);
    }

    #[test]
    fn video_frames_do_not_pace_the_window_at_the_display_refresh_rate() {
        let mut harness = Harness::new();
        harness.make_ready();
        // Let egui's fade-in animations settle: they also request repaints.
        for _ in 0..40 {
            harness.push_frame();
            harness.frame(Vec::new());
        }
        harness.push_frame();
        let output = harness.frame(Vec::new());
        assert!(harness.app.texture.is_some(), "the frame was not uploaded");
        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .unwrap_or_default();
        assert!(
            delay >= Duration::from_millis(50),
            "the window asked to repaint after {delay:?}: repainting at the \
             display refresh rate makes the client area flash black"
        );
    }

    #[test]
    fn a_one_shot_chord_keeps_the_interface_layout_stable() {
        let mut harness = Harness::new();
        harness.make_ready();
        assert_eq!(harness.app.control, ControlPhase::Live);

        let chord = kvm_core::shortcut::Chord::new(
            kvm_core::protocol::modifier::LEFT_ALT,
            [0x2B], // Alt+Tab
        );
        harness
            .app
            .run_plan(SendPlan::press_release("Alt+Tab", chord.payload()));
        assert!(harness.app.task.running);
        assert!(
            !harness.app.task.shows_progress(),
            "a 100 ms chord must not swap the panel into its progress layout"
        );
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.control,
            ControlPhase::Live,
            "a chord must not flash the paused 'task' phase"
        );

        let _ = harness.sent_keyboards();
        harness.frame(vec![key_event(Key::A, true)]);
        assert!(
            harness.sent_keyboards().is_empty(),
            "a local key leaked while a chord was running"
        );

        harness.push(PlatformEvent::TaskFinished(TaskOutcome::Completed {
            sent: 1,
            total: 1,
        }));
        harness.frame(Vec::new());
        assert!(!harness.app.task.running);
        assert!(
            harness.app.task.last_message.is_none(),
            "a finished chord must not grow the Shortcuts card with a status line"
        );
    }

    #[test]
    fn a_long_typing_task_keeps_the_progress_interface() {
        let mut harness = Harness::new();
        harness.make_ready();
        let plan = SendPlan::typing("abcdefghij").expect("plan");
        assert!(plan.duration() >= TASK_PROGRESS_MIN_DURATION);
        harness.app.run_plan(plan);
        assert!(harness.app.task.shows_progress());
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.control,
            ControlPhase::Paused(PauseReason::Task),
            "a long task still pauses control visibly"
        );
    }

    #[test]
    fn key_press_and_release_are_forwarded_as_reports() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.frame(vec![key_event(Key::A, true)]);
        harness.frame(vec![key_event(Key::A, false)]);
        let sent = harness.sent_keyboards();
        assert_eq!(sent.len(), 2, "expected press and release: {sent:?}");
        assert_eq!(sent[0].as_bytes(), &[1, 0, 0, 0, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(sent[1].as_bytes(), &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn modifier_state_is_forwarded_before_the_key() {
        let mut harness = Harness::new();
        harness.make_ready();
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        harness.frame(vec![
            Event::ModifiersChanged(ctrl),
            key_event_with(Key::C, true, ctrl),
        ]);
        let sent = harness.sent_keyboards();
        assert_eq!(sent.len(), 2, "modifier then key: {sent:?}");
        assert_eq!(sent[0].byte(2), kvm_core::protocol::modifier::LEFT_CTRL);
        assert_eq!(sent[1].byte(2), kvm_core::protocol::modifier::LEFT_CTRL);
        assert_eq!(sent[1].byte(4), 0x06);
    }

    #[test]
    fn the_release_key_stops_control_without_reaching_the_target() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.frame(vec![key_event(Key::F12, true)]);
        assert_eq!(harness.app.control, ControlPhase::Off);
        let forwarded: Vec<Payload> = harness
            .sent_keyboards()
            .into_iter()
            .filter(|payload| payload.byte(4) == 0x45)
            .collect();
        assert!(
            forwarded.is_empty(),
            "F12 leaked to the target: {forwarded:?}"
        );
    }

    #[test]
    fn live_control_requests_and_releases_the_keyboard_hook() {
        let mut harness = Harness::new();
        harness.push(PlatformEvent::HidChanged(LinkState::Ready));
        harness.push(PlatformEvent::VideoChanged {
            state: LinkState::Ready,
            info: Some(VideoInfo {
                device: "Test Capture".to_string(),
                actual: VideoMode::new(1280, 720, 30),
                format: "MJPEG".to_string(),
            }),
        });
        harness.frame(Vec::new());
        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::SetKeyboardCapture(true))),
            "live control did not capture the local keyboard: {commands:?}"
        );

        harness.push(PlatformEvent::HidChanged(LinkState::Failed(
            "gone".to_string(),
        )));
        harness.frame(Vec::new());
        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::SetKeyboardCapture(false))),
            "a paused session kept the local keyboard captured: {commands:?}"
        );
    }

    #[test]
    fn captured_windows_chords_reach_the_target_in_order() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.backend().captured.extend([
            CapturedKey {
                key: Key::SuperLeft,
                pressed: true,
                repeat: false,
            },
            CapturedKey {
                key: Key::E,
                pressed: true,
                repeat: false,
            },
            CapturedKey {
                key: Key::E,
                pressed: false,
                repeat: false,
            },
            CapturedKey {
                key: Key::SuperLeft,
                pressed: false,
                repeat: false,
            },
        ]);
        harness.frame(Vec::new());
        let sent = harness.sent_keyboards();
        assert_eq!(sent.len(), 4, "expected four reports: {sent:?}");
        assert_eq!(sent[0].byte(2), kvm_core::protocol::modifier::LEFT_GUI);
        assert_eq!(sent[1].byte(2), kvm_core::protocol::modifier::LEFT_GUI);
        assert_eq!(sent[1].byte(4), 0x08);
        assert_eq!(sent[2].byte(2), kvm_core::protocol::modifier::LEFT_GUI);
        assert_eq!(sent[3].byte(2), 0);
        assert_eq!(sent[3].byte(4), 0);
    }

    #[test]
    fn pointer_inside_the_picture_maps_across_the_hid_range() {
        let mut harness = Harness::new();
        harness.make_ready();
        let centre = harness.app.content_rect.center();
        harness.frame(vec![Event::PointerMoved(centre)]);
        let sent = harness.sent_mouse();
        assert_eq!(sent.len(), 1, "expected one mouse report: {sent:?}");
        let x = u16::from_le_bytes([sent[0].byte(3), sent[0].byte(4)]);
        let y = u16::from_le_bytes([sent[0].byte(5), sent[0].byte(6)]);
        assert!((x as i32 - 16384).abs() <= 2, "x={x}");
        assert!((y as i32 - 16384).abs() <= 2, "y={y}");
    }

    #[test]
    fn auto_mode_switches_to_relative_when_the_target_selects_boot_protocol() {
        let mut harness = Harness::new();
        harness.make_ready();
        assert_eq!(harness.app.effective_mouse_mode(), MouseMode::Absolute);

        harness.push_mouse_status(MouseTopology::Dual, kvm_core::HidProtocol::Boot);
        harness.frame(Vec::new());
        assert_eq!(harness.app.effective_mouse_mode(), MouseMode::Relative);
        let _ = harness.sent();

        harness.frame(vec![Event::MouseMoved(Vec2::new(12.0, -7.0))]);
        let sent = harness.sent_relative_mouse();
        assert_eq!(sent.len(), 1, "expected one relative report: {sent:?}");
        assert_eq!(sent[0].byte(3), 12);
        assert_eq!(sent[0].byte(4), (-7i8) as u8);
        assert!(
            harness.sent_mouse().is_empty(),
            "absolute reports must stop in relative mode"
        );
    }

    #[test]
    fn auto_mode_returns_to_absolute_after_the_boot_protocol_ends() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.push_mouse_status(MouseTopology::Dual, kvm_core::HidProtocol::Boot);
        harness.frame(Vec::new());
        harness.frame(vec![Event::MouseMoved(Vec2::new(5.0, 5.0))]);
        assert_eq!(harness.app.effective_mouse_mode(), MouseMode::Relative);

        harness.push_mouse_status(MouseTopology::Dual, kvm_core::HidProtocol::Report);
        harness.frame(Vec::new());
        assert_eq!(harness.app.effective_mouse_mode(), MouseMode::Absolute);
        let _ = harness.sent_relative_mouse();

        let centre = harness.app.content_rect.center();
        harness.frame(vec![Event::PointerMoved(centre)]);
        assert!(
            !harness.sent_mouse().is_empty(),
            "absolute movement did not resume"
        );
    }

    #[test]
    fn relative_mode_works_without_video_and_forwards_clicks() {
        let mut harness = Harness::new();
        harness.app.config.control.mouse_mode = MouseModePref::Relative;
        harness.push(PlatformEvent::HidChanged(LinkState::Ready));
        harness.frame(Vec::new());
        harness.app.start_control();
        harness.frame(Vec::new());
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.control,
            ControlPhase::Live,
            "relative control must not pause without video"
        );
        let _ = harness.sent();

        harness.frame(vec![Event::PointerButton {
            pos: Pos2::new(10.0, 10.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        harness.frame(vec![Event::PointerButton {
            pos: Pos2::new(10.0, 10.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        let sent = harness.sent_relative_mouse();
        assert_eq!(
            sent.len(),
            2,
            "press and release were not forwarded: {sent:?}"
        );
        assert_eq!(sent[0].byte(2), kvm_core::protocol::button::LEFT);
        assert_eq!(sent[1].byte(2), 0);
    }

    #[test]
    fn old_firmware_disables_relative_mode_after_three_timeouts() {
        let mut harness = Harness::new();
        harness.make_ready();
        for _ in 0..3 {
            harness.push(PlatformEvent::QueryFailed {
                kind: ReplyKind::MouseConfig,
                message: "no mouse configuration reply".to_string(),
            });
            harness.frame(Vec::new());
        }
        assert!(harness.app.mouse_config_unsupported);
        assert_eq!(harness.app.effective_mouse_mode(), MouseMode::Absolute);

        harness.app.set_mouse_mode_pref(MouseModePref::Relative);
        assert_eq!(
            harness.app.config.control.mouse_mode,
            MouseModePref::Auto,
            "relative mode was accepted on a firmware that cannot drive it"
        );
        assert!(harness
            .app
            .toasts
            .iter()
            .any(|toast| toast.tone == Tone::Warning));
    }

    #[test]
    fn relative_control_captures_the_cursor_and_releases_it_on_stop() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.config.control.mouse_mode = MouseModePref::Relative;
        harness.frame(Vec::new());
        assert!(harness.app.cursor_captured, "the cursor was not captured");

        harness.app.stop_control();
        harness.frame(Vec::new());
        assert!(!harness.app.cursor_captured, "the cursor stayed captured");
        assert!(
            harness
                .sent_relative_mouse()
                .iter()
                .any(|payload| payload.byte(2) == 0),
            "stopping control did not release the relative buttons"
        );
    }

    #[test]
    fn a_local_dialog_pauses_forwarding() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.dialog = Dialog::Leds;
        harness.frame(Vec::new());
        assert!(matches!(
            harness.app.control,
            ControlPhase::Paused(PauseReason::LocalInput)
        ));
        harness.frame(vec![key_event(Key::B, true)]);
        assert!(
            harness
                .sent_keyboards()
                .iter()
                .all(|payload| payload.byte(4) != 0x05),
            "a key leaked while a dialog was open"
        );
    }

    #[test]
    fn the_seventh_key_is_reported_instead_of_evicting_one() {
        let mut harness = Harness::new();
        harness.make_ready();
        for key in [Key::A, Key::B, Key::C, Key::D, Key::E, Key::F] {
            harness.frame(vec![key_event(key, true)]);
        }
        let _ = harness.sent_keyboards();
        harness.frame(vec![key_event(Key::G, true)]);
        let after_seventh = harness.sent_keyboards();
        assert!(
            after_seventh.is_empty(),
            "the seventh key must not produce a report: {after_seventh:?}"
        );
        assert!(
            !harness.app.toasts.is_empty(),
            "the user must be told that the key was not sent"
        );
    }

    #[test]
    fn losing_focus_releases_every_held_key() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.frame(vec![key_event(Key::A, true)]);
        let _ = harness.sent_keyboards();
        harness.frame(vec![Event::WindowFocused(false)]);
        let released = harness.sent_keyboards();
        assert!(
            released.iter().any(|payload| payload.byte(4) == 0),
            "no neutral report after focus loss: {released:?}"
        );
    }

    #[test]
    fn closing_releases_and_persists() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.frame(vec![key_event(Key::A, true)]);
        let _ = harness.sent();
        harness.app.shutdown();
        let commands = harness.commands();
        assert!(commands
            .iter()
            .any(|command| matches!(command, PlatformCommand::SaveConfig(_))));
        assert!(commands
            .iter()
            .any(|command| matches!(command, PlatformCommand::Shutdown)));
    }

    #[test]
    fn a_real_windows_ctrl_snapshot_does_not_press_the_windows_key() {
        // egui-winit sets ctrl and command together on Windows; the target must see plain Ctrl.
        let mut harness = Harness::new();
        harness.make_ready();
        let windows_ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        harness.frame(vec![
            Event::ModifiersChanged(windows_ctrl),
            key_event_with(Key::C, true, windows_ctrl),
        ]);
        let sent = harness.sent_keyboards();
        assert_eq!(sent.len(), 2, "modifier then key: {sent:?}");
        assert_eq!(sent[0].byte(2), kvm_core::protocol::modifier::LEFT_CTRL);
        assert_eq!(sent[1].byte(2), kvm_core::protocol::modifier::LEFT_CTRL);
        assert_eq!(sent[1].byte(4), 0x06);
    }

    #[test]
    fn tab_stays_live_and_space_never_clicks_a_local_button() {
        let mut harness = Harness::new();
        harness.make_ready();
        let fullscreen_before = harness.app.fullscreen;

        harness.frame(vec![key_event(Key::Tab, true)]);
        assert_eq!(
            harness.app.control,
            ControlPhase::Live,
            "Tab paused remote control"
        );
        let sent = harness.sent_keyboards();
        assert!(
            sent.iter().any(|payload| payload.byte(4) == 0x2B),
            "Tab was not forwarded: {sent:?}"
        );

        harness.frame(vec![key_event(Key::Tab, false)]);
        // Give egui a frame to settle any focus it granted for the Tab.
        harness.frame(Vec::new());
        assert_eq!(harness.app.control, ControlPhase::Live);

        // Space and Enter must reach the target, not the widget Tab may have focused.
        for key in [Key::Space, Key::Enter] {
            harness.frame(vec![key_event(key, true)]);
            harness.frame(vec![key_event(key, false)]);
        }
        assert_eq!(harness.app.control, ControlPhase::Live);
        assert!(
            !harness.app.dialog.is_open(),
            "a forwarded key opened a local dialog"
        );
        assert_eq!(
            harness.app.fullscreen, fullscreen_before,
            "a forwarded key toggled local full screen"
        );
        let sent = harness.sent_keyboards();
        assert!(sent.iter().any(|payload| payload.byte(4) == 0x2C), "Space");
        assert!(sent.iter().any(|payload| payload.byte(4) == 0x28), "Enter");
    }

    #[test]
    fn a_press_outside_the_picture_is_not_forwarded() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        // Above the letterboxed picture but still inside the video surface.
        let letterbox = Pos2::new(500.0, 100.0);
        assert!(!harness.app.content_rect.contains(letterbox));
        harness.frame(vec![Event::PointerMoved(letterbox)]);
        harness.frame(vec![Event::PointerButton {
            pos: letterbox,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        harness.frame(vec![Event::PointerButton {
            pos: letterbox,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        let mouse = harness.sent_mouse();
        assert!(
            mouse.iter().all(|payload| payload.byte(2) == 0),
            "a click outside the picture reached the target: {mouse:?}"
        );
    }

    #[test]
    fn dragging_out_of_the_picture_still_releases_the_button() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        let inside = harness.app.content_rect.center();
        harness.frame(vec![Event::PointerButton {
            pos: inside,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert!(
            harness
                .sent_mouse()
                .iter()
                .any(|payload| payload.byte(2) & 0x01 != 0),
            "the press inside the picture was not forwarded"
        );

        let outside = Pos2::new(500.0, 100.0);
        harness.frame(vec![Event::PointerMoved(outside)]);
        let dragged = harness.sent_mouse();
        let clamped = dragged
            .iter()
            .find(|payload| payload.byte(2) & 0x01 != 0)
            .expect("the drag outside the picture stopped being tracked");
        let y = u16::from_le_bytes([clamped.byte(5), clamped.byte(6)]);
        assert_eq!(y, 0, "the drag was not clamped to the picture edge");

        harness.frame(vec![Event::PointerButton {
            pos: outside,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        let released = harness.sent_mouse();
        assert!(
            released.iter().any(|payload| payload.byte(2) & 0x01 == 0),
            "no button release after dragging out of the picture: {released:?}"
        );
    }

    #[test]
    fn the_wheel_is_forwarded_only_over_the_picture() {
        let mut harness = Harness::new();
        harness.make_ready();
        let wheel = || Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, -2.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        };

        // Scrolling the side panel must not scroll the remote window.
        let panel = Pos2::new(1150.0, 400.0);
        harness.frame(vec![Event::PointerMoved(panel)]);
        let _ = harness.sent();
        harness.frame(vec![wheel()]);
        let scroll = harness.sent_mouse();
        assert!(
            scroll.iter().all(|payload| payload.byte(7) == 0),
            "the side panel wheel leaked to the target: {scroll:?}"
        );

        let inside = harness.app.content_rect.center();
        harness.frame(vec![Event::PointerMoved(inside)]);
        let _ = harness.sent();
        harness.frame(vec![wheel()]);
        let scroll = harness.sent_mouse();
        assert!(
            scroll.iter().any(|payload| payload.byte(7) != 0),
            "the wheel over the picture was not forwarded: {scroll:?}"
        );
    }

    #[test]
    fn an_open_popup_pauses_control_and_swallows_picture_clicks() {
        let mut harness = Harness::new();
        harness.make_ready();
        let popup_id = egui::Id::unique("kvm-test-popup");
        let inside = harness.app.content_rect.center();

        // A menu overlay is on top of the video: the picture is not clickable.
        egui::Popup::open_id(&harness.ctx, popup_id);
        harness.frame(vec![Event::PointerButton {
            pos: inside,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert!(
            matches!(
                harness.app.control,
                ControlPhase::Paused(PauseReason::LocalInput)
            ),
            "an open popup must pause remote control, got {:?}",
            harness.app.control
        );
        assert!(
            harness.sent_mouse().is_empty(),
            "a click through an open popup reached the target"
        );
    }

    #[test]
    fn a_local_text_field_still_pastes_with_clipboard_shortcuts_disabled() {
        let mut harness = Harness::new();
        harness.app.open_text_input();
        harness.frame(Vec::new());
        let centre = harness.screen.center();
        harness.click(centre);
        harness.frame(Vec::new());
        assert!(
            harness.ctx.text_edit_focused(),
            "the click did not focus the text field"
        );
        let _ = harness.commands();

        // clipboard_shortcuts off sends a plain key event; we must read the clipboard ourselves.
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        harness.frame(vec![key_event_with(Key::V, true, ctrl)]);
        assert!(
            harness
                .commands()
                .iter()
                .any(|command| matches!(command, PlatformCommand::ReadClipboard)),
            "Ctrl+V in a local text field did not request the clipboard"
        );

        harness.push(PlatformEvent::Clipboard(Some("hello".to_string())));
        harness.frame(Vec::new());
        match &harness.app.dialog {
            Dialog::TextInput(state) => assert_eq!(state.text, "hello"),
            other => panic!("unexpected dialog {other:?}"),
        }
    }

    #[test]
    fn right_hand_modifiers_keep_their_side() {
        let mut harness = Harness::new();
        harness.make_ready();
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        // egui-winit sends the side-agnostic snapshot first; no phantom left Ctrl may precede it.
        harness.frame(vec![
            Event::ModifiersChanged(ctrl),
            key_event_with(Key::ControlRight, true, ctrl),
        ]);
        let sent = harness.sent_keyboards();
        assert_eq!(
            sent.len(),
            1,
            "the snapshot added a phantom left Ctrl: {sent:?}"
        );
        assert_eq!(sent[0].byte(2), kvm_core::protocol::modifier::RIGHT_CTRL);

        harness.frame(vec![
            Event::ModifiersChanged(Modifiers::NONE),
            key_event(Key::ControlRight, false),
        ]);
        let sent = harness.sent_keyboards();
        assert_eq!(
            sent.last().map(|payload| payload.byte(2)),
            Some(0),
            "Right Ctrl was not released: {sent:?}"
        );
    }

    #[test]
    fn lock_menu_and_iso_keys_reach_the_target() {
        let mut harness = Harness::new();
        harness.make_ready();
        for (key, usage) in [
            (Key::CapsLock, 0x39),
            (Key::NumLock, 0x53),
            (Key::Menu, 0x65),
            (Key::IntlBackslash, 0x64),
        ] {
            harness.frame(vec![key_event(key, true)]);
            harness.frame(vec![key_event(key, false)]);
            let sent = harness.sent_keyboards();
            assert!(
                sent.iter().any(|payload| payload.byte(4) == usage),
                "{key:?} ({usage:#04X}) was not forwarded: {sent:?}"
            );
        }
    }

    #[test]
    fn a_modifier_and_its_key_keep_their_order_within_one_frame() {
        let mut harness = Harness::new();
        harness.make_ready();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        // Snapshot, key down, key up, snapshot: the burst the old two-pass loop reordered.
        harness.frame(vec![
            Event::ModifiersChanged(shift),
            key_event_with(Key::A, true, shift),
            key_event_with(Key::A, false, shift),
            Event::ModifiersChanged(Modifiers::NONE),
        ]);
        let sent = harness.sent_keyboards();
        let states: Vec<(u8, u8)> = sent
            .iter()
            .map(|payload| (payload.byte(2), payload.byte(4)))
            .collect();
        assert_eq!(
            states,
            vec![
                (kvm_core::protocol::modifier::LEFT_SHIFT, 0),
                (kvm_core::protocol::modifier::LEFT_SHIFT, 0x04),
                (kvm_core::protocol::modifier::LEFT_SHIFT, 0),
                (0, 0),
            ],
            "Shift and A were reordered: {sent:?}"
        );
    }

    #[test]
    fn a_pointer_burst_only_forwards_the_last_position() {
        let mut harness = Harness::new();
        harness.make_ready();
        let centre = harness.app.content_rect.center();
        let last = centre + Vec2::new(40.0, 20.0);
        harness.frame(vec![
            Event::PointerMoved(centre - Vec2::new(80.0, 40.0)),
            Event::PointerMoved(centre),
            Event::PointerMoved(last),
        ]);
        let sent = harness.sent_mouse();
        assert_eq!(sent.len(), 1, "a burst produced several reports: {sent:?}");
        let x = u16::from_le_bytes([sent[0].byte(3), sent[0].byte(4)]);
        let y = u16::from_le_bytes([sent[0].byte(5), sent[0].byte(6)]);
        let width = harness.app.content_rect.width();
        let height = harness.app.content_rect.height();
        let expected_x =
            (((last.x - harness.app.content_rect.min.x) / width) * 32767.0).round() as i32;
        let expected_y =
            (((last.y - harness.app.content_rect.min.y) / height) * 32767.0).round() as i32;
        assert!(
            (x as i32 - expected_x).abs() <= 1,
            "x={x} expected {expected_x}"
        );
        assert!(
            (y as i32 - expected_y).abs() <= 1,
            "y={y} expected {expected_y}"
        );
    }

    #[test]
    fn release_all_reports_a_neutral_keyboard_and_both_mice_even_when_idle() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        harness.app.row_release_all();
        let sent = harness.sent();
        assert_eq!(
            sent.len(),
            3,
            "a manual release must send both pointers: {sent:?}"
        );
        assert_eq!(sent[0].command(), kvm_core::protocol::command::KEYBOARD);
        assert_eq!(sent[0].as_bytes(), &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(sent[1].command(), kvm_core::protocol::command::MOUSE);
        assert_eq!(sent[1].byte(2), 0);
        // Never (0, 0): that would be a visible jump to the target's corner.
        let x = u16::from_le_bytes([sent[1].byte(3), sent[1].byte(4)]);
        let y = u16::from_le_bytes([sent[1].byte(5), sent[1].byte(6)]);
        assert_ne!((x, y), (0, 0));
        assert_eq!(sent[2], kvm_core::protocol::neutral_relative_mouse());
    }

    #[test]
    fn connecting_never_teleports_the_pointer_to_the_origin() {
        let mut harness = Harness::new();
        harness.make_ready();
        let sent = harness.sent();
        assert!(
            sent.iter()
                .all(|payload| payload.command() != kvm_core::protocol::command::MOUSE),
            "a mouse report was sent before the pointer ever moved: {sent:?}"
        );
    }

    #[test]
    fn f11_belongs_to_the_target_while_control_is_live() {
        let mut harness = Harness::new();
        harness.make_ready();
        let was_fullscreen = harness.app.fullscreen;
        harness.frame(vec![key_event(Key::F11, true)]);
        assert_eq!(
            harness.app.fullscreen, was_fullscreen,
            "F11 toggled local full screen while controlling"
        );
        assert!(
            harness
                .sent_keyboards()
                .iter()
                .any(|payload| payload.byte(4) == 0x44),
            "F11 was not forwarded to the target"
        );
        harness.frame(vec![key_event(Key::F11, false)]);

        // Outside live control it is still the local full-screen shortcut.
        harness.app.stop_control();
        harness.frame(Vec::new());
        let _ = harness.sent();
        harness.frame(vec![key_event(Key::F11, true)]);
        assert!(harness.app.fullscreen, "F11 no longer toggles full screen");
    }

    #[test]
    fn a_write_failure_stops_control_and_forces_a_release() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        harness.push(PlatformEvent::SendFailed(
            "the HID write queue is full".to_string(),
        ));
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.control,
            ControlPhase::Off,
            "an overloaded writer must stop remote control"
        );
        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::SendRelease { .. })),
            "no forced release was queued: {commands:?}"
        );
        assert!(
            harness
                .app
                .toasts
                .iter()
                .any(|toast| toast.tone == Tone::Danger),
            "the user was not told about the failed report"
        );
    }

    #[test]
    fn a_high_dpi_monitor_does_not_shrink_the_default_window() {
        // 4K at 200%: egui-winit already reports 1920x1080 logical points, not physical pixels.
        assert_eq!(
            window_fit_target(Vec2::new(1320.0, 840.0), Vec2::new(1920.0, 1080.0)),
            None
        );
        // A genuinely small screen is still reduced.
        assert_eq!(
            window_fit_target(Vec2::new(1320.0, 840.0), Vec2::new(1280.0, 720.0)),
            Some(Vec2::new(1256.0, 620.0))
        );
        // The minimum size declared in `main.rs` is never undercut.
        assert_eq!(
            window_fit_target(Vec2::new(1320.0, 840.0), Vec2::new(800.0, 480.0)),
            Some(Vec2::new(980.0, 620.0))
        );
    }

    #[test]
    fn identical_capture_cards_are_distinguished_by_index() {
        let mut harness = Harness::new();
        harness.push(PlatformEvent::VideoDevices(vec![
            VideoDevice::new(0, "USB Video"),
            VideoDevice::new(1, "USB Video"),
            VideoDevice::new(2, "Other"),
        ]));
        harness.frame(Vec::new());
        harness.app.config.video.device_name = Some("USB Video".to_string());
        harness.app.config.video.device_index = Some(1);

        let preferred = harness.app.preferred_device().expect("device");
        assert_eq!(preferred.index, 1, "the second card was not selected");
        assert!(harness.app.is_selected_device(&preferred));
        assert!(!harness
            .app
            .is_selected_device(&harness.app.video_devices[0]));
        assert_eq!(
            harness.app.device_label(&harness.app.video_devices[0]),
            "USB Video  #0"
        );
        assert_eq!(
            harness.app.device_label(&harness.app.video_devices[2]),
            "Other"
        );
    }

    #[test]
    fn one_repaint_uploads_one_frame_even_when_several_are_waiting() {
        // Draining the frame slot in a `while let` re-uploaded a frame that arrived mid-upload.
        let mut harness = Harness::new();
        harness.make_ready();
        harness.push_frame();
        harness.backend().repeat_frames = 2;
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.frame.frames, 1,
            "one repaint uploaded {} frames",
            harness.app.frame.frames
        );
    }

    #[test]
    fn toasts_expire_on_the_egui_clock() {
        // Notifications use the egui clock now, so advancing time (not sleeping) must expire them.
        let mut harness = Harness::new();
        harness.make_ready();
        assert!(!harness.app.toasts.is_empty(), "no toast was created");
        // The harness advances 1/60 s per frame; 6 s is past the 4.5 s lifetime.
        for _ in 0..(60 * 6) {
            harness.frame(Vec::new());
        }
        assert!(
            harness.app.toasts.is_empty(),
            "toasts survived the interface clock passing their lifetime"
        );
    }

    #[test]
    fn an_imported_configuration_is_written_immediately() {
        // Explicit import: written at once and allowed to replace an unparsable file.
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        let _ = harness.commands();
        harness.push(PlatformEvent::ConfigImported {
            config: Box::new(kvm_core::Config::default()),
            report: Box::new(kvm_core::config::MigrationReport::default()),
        });
        harness.frame(Vec::new());
        let commands = harness.commands();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, PlatformCommand::SaveConfigExplicit(_))),
            "an imported configuration was not persisted: {commands:?}"
        );
    }

    #[test]
    fn a_successful_save_is_silent_but_a_failure_is_reported() {
        // Auto-saves are background work; only failures toast.
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.commands();
        harness.push(PlatformEvent::ConfigSaved(Ok(())));
        harness.frame(Vec::new());
        assert!(
            harness
                .app
                .toasts
                .iter()
                .all(|toast| toast.tone != Tone::Success || !toast.text.contains("saved")),
            "a successful save still announced itself"
        );

        harness.push(PlatformEvent::ConfigSaved(Err("disk full".to_string())));
        harness.frame(Vec::new());
        assert!(
            harness
                .app
                .toasts
                .iter()
                .any(|toast| toast.tone == Tone::Danger && toast.text.contains("disk full")),
            "a failed save was swallowed"
        );
    }

    #[test]
    fn clicking_the_toolbar_never_reaches_the_target() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        // The logo area: inside the toolbar, far away from every menu trigger.
        let toolbar = Pos2::new(30.0, 30.0);
        assert!(!harness.app.content_rect.contains(toolbar));
        harness.click(toolbar);
        assert!(
            harness.sent_mouse().is_empty(),
            "a toolbar click leaked to the target"
        );
        assert_eq!(harness.app.control, ControlPhase::Live);
    }

    #[test]
    fn clicking_the_side_panel_never_reaches_the_target() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.sent();
        let panel = Pos2::new(harness.screen.width() - 60.0, 220.0);
        assert!(!harness.app.content_rect.contains(panel));
        harness.click(panel);
        assert!(
            harness.sent_mouse().is_empty(),
            "a side panel click leaked to the target"
        );
    }

    #[test]
    fn the_usb_switch_choice_survives_frames_and_is_applied() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.dialog = Dialog::UsbSwitch {
            selected: Some(UsbSwitchMode::Controller),
        };
        harness.frame(Vec::new());
        // The choice must live in the dialog across frames; a local copy would resend the old mode.
        match &mut harness.app.dialog {
            Dialog::UsbSwitch { selected } => *selected = Some(UsbSwitchMode::Controlled),
            other => panic!("unexpected dialog {other:?}"),
        }
        harness.frame(Vec::new());
        match &harness.app.dialog {
            Dialog::UsbSwitch { selected } => {
                assert_eq!(*selected, Some(UsbSwitchMode::Controlled));
            }
            other => panic!("the dialog was closed: {other:?}"),
        }

        harness.app.apply_usb_mode(UsbSwitchMode::Controlled);
        harness.frame(Vec::new());
        assert!(
            harness.commands().iter().any(|command| matches!(
                command,
                PlatformCommand::UsbSwitch(UsbSwitchMode::Controlled)
            )),
            "Apply did not send the newly selected mode"
        );
    }

    #[test]
    fn escape_cancels_a_recording_instead_of_closing_the_settings_dialog() {
        let mut harness = Harness::new();
        harness.app.open_settings();
        harness.frame(Vec::new());
        match &mut harness.app.dialog {
            Dialog::Settings(state) => state.capturing = Some(0),
            other => panic!("unexpected dialog {other:?}"),
        }
        harness.frame(vec![key_event(Key::Escape, true)]);
        match &harness.app.dialog {
            Dialog::Settings(state) => {
                assert!(
                    state.capturing.is_none(),
                    "Escape did not stop the recording"
                );
            }
            other => panic!("Escape closed the settings dialog: {other:?}"),
        }

        // Outside a recording, Escape still closes dialogs as before.
        harness.frame(vec![key_event(Key::Escape, false)]);
        harness.frame(vec![key_event(Key::Escape, true)]);
        assert!(!harness.app.dialog.is_open());
    }

    #[test]
    fn reopening_the_text_dialog_restores_the_draft() {
        let mut harness = Harness::new();
        let draft = "first line\nsecond line";
        harness.app.text_draft = draft.to_string();
        harness.app.open_text_input();
        match &harness.app.dialog {
            Dialog::TextInput(state) => {
                assert_eq!(state.text, draft);
                assert!(state.is_sendable());
            }
            other => panic!("unexpected dialog {other:?}"),
        }
    }

    #[test]
    fn a_cancelled_screenshot_is_not_an_error() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.commands();
        harness.push(PlatformEvent::Screenshot(Err("cancelled".to_string())));
        harness.frame(Vec::new());
        assert!(
            harness
                .app
                .toasts
                .iter()
                .all(|toast| toast.tone != Tone::Danger),
            "cancelling the save dialog raised a red error toast"
        );
        assert!(!harness.app.screenshot_pending);
    }

    #[test]
    fn quick_screenshot_and_clipboard_copy_dispatch_expected_targets() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.push_frame();
        harness.frame(Vec::new());
        let _ = harness.commands();

        // Default action is QuickSave without a dialog.
        harness.app.config.capture.save_dir = Some("C:\\Captures".to_string());
        harness.app.request_screenshot();
        assert!(harness.app.screenshot_pending);
        let commands = harness.commands();
        assert!(commands.iter().any(|cmd| matches!(
            cmd,
            PlatformCommand::Screenshot(ScreenshotTarget::QuickSave {
                save_dir: Some(dir),
            }) if dir == "C:\\Captures"
        )));

        harness.push(PlatformEvent::Screenshot(Ok(ScreenshotOutcome::Saved(
            "C:\\Captures\\kvm-20260101-120000.png".to_string(),
        ))));
        harness.frame(Vec::new());
        assert!(!harness.app.screenshot_pending);
        assert_eq!(
            harness.app.last_screenshot.as_deref(),
            Some("C:\\Captures\\kvm-20260101-120000.png")
        );

        // One-click clipboard copy.
        harness
            .app
            .request_screenshot_with(ScreenshotAction::CopyToClipboard);
        let commands = harness.commands();
        assert!(commands.iter().any(|cmd| matches!(
            cmd,
            PlatformCommand::Screenshot(ScreenshotTarget::CopyToClipboard)
        )));
        harness.push(PlatformEvent::Screenshot(Ok(ScreenshotOutcome::Copied)));
        harness.frame(Vec::new());
        assert!(!harness.app.screenshot_pending);
        assert!(harness
            .app
            .toasts
            .iter()
            .any(|toast| toast.tone == Tone::Success));
    }

    #[test]
    fn recording_lifecycle_tracks_duration_and_stops_on_video_disconnect() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.push_frame();
        harness.frame(Vec::new());
        let _ = harness.commands();

        harness.app.toggle_recording();
        assert!(harness.app.recording.pending);
        let commands = harness.commands();
        assert!(commands.iter().any(|cmd| matches!(
            cmd,
            PlatformCommand::StartRecording {
                include_audio: true,
                format: RecordingFormatPref::Auto,
                ..
            }
        )));

        harness.push(PlatformEvent::RecordingChanged {
            active: true,
            format: Some("MP4".to_string()),
            with_audio: true,
            error: None,
        });
        harness.frame(Vec::new());
        assert!(harness.app.recording.active);
        assert!(!harness.app.recording.pending);
        assert_eq!(harness.app.recording.format.as_deref(), Some("MP4"));

        // Advance UI clock by 5 seconds and check elapsed duration.
        harness.time += 5.0;
        harness.frame(Vec::new());
        assert_eq!(harness.app.recording.elapsed_secs(harness.app.now), 5);

        // Disconnecting video automatically sends StopRecording.
        harness.app.disconnect_video();
        let commands = harness.commands();
        assert!(commands
            .iter()
            .any(|cmd| matches!(cmd, PlatformCommand::StopRecording)));

        harness.push(PlatformEvent::RecordingFinished(Ok(
            crate::commands::RecordingOutcome {
                path: "kvm-20260101-120000.mp4".to_string(),
                duration_secs: 5,
                bytes: 2 * 1024 * 1024,
            },
        )));
        harness.frame(Vec::new());
        assert!(!harness.app.recording.active);
        assert_eq!(
            harness.app.recording.last_saved.as_deref(),
            Some("kvm-20260101-120000.mp4")
        );
    }

    #[test]
    fn connecting_queries_every_status_card_without_a_dialog() {
        let mut harness = Harness::new();
        harness.push(PlatformEvent::HidChanged(LinkState::Ready));
        harness.frame(Vec::new());
        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::LedState)
            )),
            "the LED state was not queried in the background: {commands:?}"
        );
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::UsbSwitchStatus)
            )),
            "the USB state was not queried in the background: {commands:?}"
        );
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::MouseConfig)
            )),
            "the mouse protocol was not queried in the background: {commands:?}"
        );
        assert!(!harness.app.dialog.is_open());
    }

    #[test]
    fn the_led_state_polls_while_the_panel_is_visible() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.commands();
        for _ in 0..130 {
            harness.frame(Vec::new());
        }
        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::LedState)
            )),
            "the visible LED card was not polled: {commands:?}"
        );
    }

    #[test]
    fn a_lock_key_schedules_a_silent_led_refresh() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.start_control();
        harness.frame(Vec::new());
        harness.push(PlatformEvent::Reply(Reply::LedState(
            kvm_core::protocol::LedState::from_raw(0),
        )));
        harness.frame(Vec::new());
        let _ = harness.commands();
        harness.frame(vec![key_event(Key::CapsLock, true)]);
        harness.frame(vec![key_event(Key::CapsLock, false)]);
        for _ in 0..20 {
            harness.frame(Vec::new());
        }
        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::LedState)
            )),
            "a forwarded lock key did not refresh the LED state: {commands:?}"
        );
    }

    #[test]
    fn a_silent_led_query_failure_keeps_the_value_and_does_not_toast() {
        let mut harness = Harness::new();
        harness.make_ready();
        let before = harness.app.led;
        harness.push(PlatformEvent::QueryFailed {
            kind: kvm_core::ReplyKind::LedState,
            message: "no reply".to_string(),
        });
        harness.frame(Vec::new());
        assert_eq!(harness.app.led, before);
        assert!(
            harness
                .app
                .toasts
                .iter()
                .all(|toast| !toast.text.contains("LED")),
            "a silent LED query failure raised a toast"
        );
    }

    #[test]
    fn the_interface_starts_in_chinese_and_switches_language_immediately() {
        let mut harness = Harness::new();
        harness.frame(Vec::new());
        assert_eq!(
            harness.app.config().interface.language,
            LanguagePref::Chinese
        );
        assert_eq!(harness.app.t("Settings"), "设置");

        let _ = harness.commands();
        harness.app.set_language(LanguagePref::English);
        assert_eq!(
            harness.app.config().interface.language,
            LanguagePref::English
        );
        assert_eq!(harness.app.t("Settings"), "Settings");
        assert!(
            harness
                .commands()
                .iter()
                .any(|command| matches!(command, PlatformCommand::SaveConfig(_))),
            "the language choice was not persisted"
        );

        harness.app.set_language(LanguagePref::Chinese);
        assert_eq!(harness.app.t("Settings"), "设置");
    }

    #[test]
    fn switching_language_keeps_a_settings_draft_in_step() {
        let mut harness = Harness::new();
        harness.app.open_settings();
        harness.app.set_language(LanguagePref::English);
        match &harness.app.dialog {
            Dialog::Settings(state) => {
                assert_eq!(state.draft.interface.language, LanguagePref::English);
            }
            other => panic!("the settings dialog closed: {other:?}"),
        }
        // Applying the draft must not revert the language that is already in use.
        harness.app.set_language(LanguagePref::Chinese);
        match &harness.app.dialog {
            Dialog::Settings(state) => {
                assert_eq!(state.draft.interface.language, LanguagePref::Chinese);
            }
            other => panic!("the settings dialog closed: {other:?}"),
        }
    }

    #[test]
    fn a_usb_switch_toasts_only_the_confirmed_mode() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.apply_usb_mode(UsbSwitchMode::Controlled);
        harness.frame(Vec::new());
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(
            kvm_core::protocol::UsbSwitchStatus {
                power: true,
                select: false,
                enable: false,
                master_power: true,
                slave_power: false,
                slave_vbus_present: true,
                busy: false,
                cooldown: false,
                target_mode: UsbSwitchMode::Controller,
                phase: kvm_core::UsbSwitchPhase::Idle,
                last_error: UsbSwitchError::None,
                event_seq: 1,
            },
        )));
        harness.frame(Vec::new());
        let stale = harness
            .app
            .lang()
            .usb_path(harness.app.t(UsbSwitchMode::Controller.label()));
        assert!(
            harness.app.toasts.iter().all(|toast| toast.text != stale),
            "a stale reply was reported as the switch result"
        );
        assert!(harness.app.usb.busy, "the switch should still be pending");
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(
            kvm_core::protocol::UsbSwitchStatus {
                power: true,
                select: true,
                enable: false,
                master_power: false,
                slave_power: true,
                slave_vbus_present: true,
                busy: false,
                cooldown: false,
                target_mode: UsbSwitchMode::Controlled,
                phase: kvm_core::UsbSwitchPhase::Idle,
                last_error: UsbSwitchError::None,
                event_seq: 2,
            },
        )));
        harness.frame(Vec::new());
        let confirmed = harness
            .app
            .lang()
            .usb_path(harness.app.t(UsbSwitchMode::Controlled.label()));
        assert!(
            harness
                .app
                .toasts
                .iter()
                .any(|toast| toast.text == confirmed),
            "the confirmed mode was not reported"
        );
        assert!(!harness.app.usb.busy);
    }

    #[test]
    fn opening_the_usb_dialog_refreshes_without_waiting_for_the_reply() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.commands();
        harness.app.open_usb_switch();
        assert!(matches!(
            harness.app.dialog,
            Dialog::UsbSwitch {
                selected: Some(UsbSwitchMode::Controller)
            }
        ));
        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::UsbSwitchStatus)
            )),
            "opening the USB dialog did not refresh the state: {commands:?}"
        );
    }

    #[test]
    fn opening_the_led_dialog_refreshes_immediately() {
        let mut harness = Harness::new();
        harness.make_ready();
        let _ = harness.commands();
        harness.app.open_led_dialog();
        assert!(matches!(harness.app.dialog, Dialog::Leds));
        let commands = harness.commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                PlatformCommand::Query(kvm_core::ReplyKind::LedState)
            )),
            "opening the LED dialog did not refresh the state: {commands:?}"
        );
    }

    #[test]
    fn usb_cold_switch_rejection_power_loss_and_cooldown_behave_cleanly() {
        use kvm_core::{UsbSwitchPhase, UsbSwitchStatus};

        let make_status = |mode: UsbSwitchMode,
                           slv_vbus: bool,
                           busy: bool,
                           cooldown: bool,
                           phase: UsbSwitchPhase,
                           last_error: UsbSwitchError,
                           event_seq: u8| {
            let (power, select, enable, master_power, slave_power) = match mode {
                UsbSwitchMode::Disconnected => (false, false, true, false, false),
                UsbSwitchMode::Controller => (true, false, false, true, false),
                UsbSwitchMode::Controlled => (true, true, false, false, true),
            };
            UsbSwitchStatus {
                power,
                select,
                enable,
                master_power,
                slave_power,
                slave_vbus_present: slv_vbus,
                busy,
                cooldown,
                target_mode: mode,
                phase,
                last_error,
                event_seq,
            }
        };

        let mut harness = Harness::new();
        harness.make_ready();
        harness.app.toasts.clear();

        // Initial Master state with Target 5V present.
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(make_status(
            UsbSwitchMode::Controller,
            true,
            false,
            false,
            UsbSwitchPhase::Idle,
            UsbSwitchError::None,
            1,
        ))));
        harness.frame(Vec::new());
        assert_eq!(harness.app.usb.slave_vbus_present(), Some(true));

        // Request switch to Controlled: intermediate busy=true must NOT clear usb.busy or fail.
        harness.app.apply_usb_mode(UsbSwitchMode::Controlled);
        harness.frame(Vec::new());
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(make_status(
            UsbSwitchMode::Disconnected,
            true,
            true,
            false,
            UsbSwitchPhase::PowerOffDischarge,
            UsbSwitchError::None,
            1,
        ))));
        harness.frame(Vec::new());
        assert!(harness.app.usb.busy);
        assert_eq!(harness.app.usb_requested, Some(UsbSwitchMode::Controlled));

        // Arrival of final Controlled state with cooldown=true confirms and schedules cooldown unlock.
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(make_status(
            UsbSwitchMode::Controlled,
            true,
            false,
            true,
            UsbSwitchPhase::Cooldown,
            UsbSwitchError::None,
            2,
        ))));
        harness.frame(Vec::new());
        assert!(!harness.app.usb.busy);
        assert!(harness.app.usb.in_cooldown());
        assert!(harness.app.usb_refresh_at.is_some());

        // Cooldown ends -> unlocked.
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(make_status(
            UsbSwitchMode::Controlled,
            true,
            false,
            false,
            UsbSwitchPhase::Idle,
            UsbSwitchError::None,
            2,
        ))));
        harness.frame(Vec::new());
        assert!(!harness.app.usb.in_cooldown());

        // Runtime SLV_VBUS loss triggers exactly ONE warning toast, deduplicated by event_seq.
        harness.app.toasts.clear();
        let loss_status = make_status(
            UsbSwitchMode::Disconnected,
            false,
            false,
            false,
            UsbSwitchPhase::Idle,
            UsbSwitchError::SlaveVbusLost,
            3,
        );
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(loss_status)));
        harness.frame(Vec::new());
        assert_eq!(harness.app.toasts.len(), 1);
        assert_eq!(harness.app.toasts[0].tone, Tone::Warning);

        // Repeated poll with identical event_seq must NOT duplicate the toast.
        harness.push(PlatformEvent::Reply(Reply::UsbSwitch(loss_status)));
        harness.frame(Vec::new());
        assert_eq!(harness.app.toasts.len(), 1);

        // Attempting to switch to Target while SLV_VBUS is absent is blocked client-side.
        let _ = harness.commands();
        harness.app.apply_usb_mode(UsbSwitchMode::Controlled);
        harness.frame(Vec::new());
        assert!(
            harness
                .commands()
                .iter()
                .all(|cmd| !matches!(cmd, PlatformCommand::UsbSwitch(_))),
            "switch to Target should be blocked when SLV_VBUS is absent"
        );
        assert!(!harness.app.usb.busy);
    }

    #[test]
    fn the_one_to_one_window_size_accounts_for_the_chrome() {
        // 1920x1080 + panel 296 + 2 x (margin 12 + bezel 10) + toolbar 60 + status bar 40.
        assert_eq!(
            video_window_size(1920, 1080, Some(296.0)),
            Vec2::new(2260.0, 1224.0)
        );
        assert_eq!(
            video_window_size(1920, 1080, None),
            Vec2::new(1964.0, 1224.0)
        );
    }

    #[test]
    fn external_video_frames_update_texture_and_resolution_once_per_sequence() {
        let mut harness = Harness::new();
        harness.make_ready();
        harness.backend().external_frame = Some(ExternalVideoFrame {
            texture_id: egui::TextureId::User(42),
            width: 1920,
            height: 1080,
            sequence: 1,
        });
        harness.frame(Vec::new());
        assert_eq!(harness.app.frame.frames, 1);
        assert_eq!(harness.app.frame.width, 1920);
        assert_eq!(harness.app.frame.height, 1080);
        assert_eq!(harness.app.video_info.as_ref().unwrap().actual.width, 1920);

        // Same sequence must not double-count frames.
        harness.backend().external_frame = Some(ExternalVideoFrame {
            texture_id: egui::TextureId::User(42),
            width: 1920,
            height: 1080,
            sequence: 1,
        });
        harness.frame(Vec::new());
        assert_eq!(harness.app.frame.frames, 1);

        // New sequence increments frame count and updates resolution dynamically.
        harness.backend().external_frame = Some(ExternalVideoFrame {
            texture_id: egui::TextureId::User(42),
            width: 1024,
            height: 768,
            sequence: 2,
        });
        harness.frame(Vec::new());
        assert_eq!(harness.app.frame.frames, 2);
        assert_eq!(harness.app.frame.width, 1024);
        assert_eq!(harness.app.frame.height, 768);
        assert_eq!(harness.app.video_info.as_ref().unwrap().actual.width, 1024);
    }

    #[test]
    fn web_capabilities_drive_interactive_hid_audio_and_dom_bridges() {
        let web_caps = PlatformCapabilities {
            local_tools: false,
            window_resize: false,
            video_format_selection: false,
            hid_user_gesture: true,
            keyboard_lock_in_fullscreen: true,
            audio_monitoring: true,
            capture_directory: false,
            video_recording: true,
            recording_format_selection: true,
        };
        let mut app = KvmApp::new(
            kvm_core::Config::default(),
            Box::new(NullBackend::with_capabilities(web_caps)),
        );
        let ctx = egui::Context::default();
        app.start();
        {
            let backend = app
                .backend
                .as_any_mut()
                .and_then(|any| any.downcast_mut::<NullBackend>())
                .unwrap();
            assert!(backend
                .commands
                .iter()
                .any(|c| matches!(c, PlatformCommand::RefreshAudioDevices)));
            backend.commands.clear();
        }

        // Reconnect HID uses ConnectHidInteractive on web.
        app.reconnect_hid();
        {
            let backend = app
                .backend
                .as_any_mut()
                .and_then(|any| any.downcast_mut::<NullBackend>())
                .unwrap();
            assert!(matches!(
                backend.commands.as_slice(),
                [PlatformCommand::ConnectHidInteractive]
            ));
            backend.commands.clear();
        }

        // Fullscreen toggle emits SetFullscreen and responds to FullscreenChanged.
        app.toggle_fullscreen(&ctx);
        assert!(app.fullscreen);
        {
            let backend = app
                .backend
                .as_any_mut()
                .and_then(|any| any.downcast_mut::<NullBackend>())
                .unwrap();
            assert!(backend
                .commands
                .iter()
                .any(|c| matches!(c, PlatformCommand::SetFullscreen(true))));
            backend.push(PlatformEvent::FullscreenChanged(false));
            backend.commands.clear();
        }
        let mut harness = Harness {
            ctx,
            app,
            screen: Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)),
            time: 0.0,
        };
        harness.frame(Vec::new());
        assert!(!harness.app.fullscreen);

        // Audio starts muted; toggling sends SetAudioMonitor(true); disconnect_video turns it off.
        assert!(!harness.app.audio_state.active);
        harness.app.toggle_audio_monitor();
        assert!(harness
            .commands()
            .iter()
            .any(|c| matches!(c, PlatformCommand::SetAudioMonitor { enabled: true, .. })));
        harness.push(PlatformEvent::AudioChanged {
            active: true,
            device: Some("USB Digital Audio".to_string()),
            error: None,
        });
        harness.frame(Vec::new());
        assert!(harness.app.audio_state.active);
        harness.app.disconnect_video();
        assert!(harness
            .commands()
            .iter()
            .any(|c| matches!(c, PlatformCommand::SetAudioMonitor { enabled: false, .. })));
    }

    #[test]
    fn lock_key_auto_sync_runs_once_silently_when_enabled() {
        let mut harness = Harness::new();
        harness.app.config.control.sync_lock_keys_on_control = true;
        // Host has Num=ON, Caps=OFF; target has Num=OFF, Caps=ON, Scroll=ON.
        harness.backend().host_leds = Some(kvm_core::LedState::from_raw(0b001));
        harness.push(PlatformEvent::HidChanged(LinkState::Ready));
        harness.push(PlatformEvent::VideoChanged {
            state: LinkState::Ready,
            info: Some(VideoInfo {
                device: "Test Capture".to_string(),
                actual: VideoMode::new(1280, 720, 30),
                format: "MJPEG".to_string(),
            }),
        });
        // Entering control before target LEDs arrive arms lock_sync_pending without sending a plan yet.
        harness.frame(Vec::new());
        assert_eq!(harness.app.control, ControlPhase::Live);
        assert!(harness.app.lock_sync_pending);
        assert!(harness
            .commands()
            .iter()
            .all(|cmd| !matches!(cmd, PlatformCommand::RunPlan(_))));

        // Once the target LED push/reply arrives, a single silent LockSync plan runs.
        harness.push(PlatformEvent::Reply(Reply::LedState(
            kvm_core::LedState::from_raw(0b110),
        )));
        harness.frame(Vec::new());
        assert!(!harness.app.lock_sync_pending);
        let plan = harness
            .commands()
            .into_iter()
            .find_map(|cmd| match cmd {
                PlatformCommand::RunPlan(plan) => Some(plan),
                _ => None,
            })
            .expect("expected LockSync plan");
        assert_eq!(plan.kind(), kvm_core::PlanKind::LockSync);
        assert_eq!(plan.total_steps(), 2);
        assert_eq!(plan.actions()[0].payload.byte(4), 0x53); // Num Lock
        assert_eq!(plan.actions()[2].payload.byte(4), 0x39); // Caps Lock

        // Completing a silent LockSync plan must not emit a completion toast.
        harness.app.toasts.clear();
        harness.push(PlatformEvent::TaskFinished(TaskOutcome::Completed {
            sent: 2,
            total: 2,
        }));
        harness.frame(Vec::new());
        assert!(
            harness.app.toasts.is_empty(),
            "silent lock sync should not toast"
        );
        assert!(!harness.app.task.running);

        // Even if the target did not change its LEDs, we must not loop.
        harness.push(PlatformEvent::Reply(Reply::LedState(
            kvm_core::LedState::from_raw(0b110),
        )));
        harness.frame(Vec::new());
        assert!(harness
            .commands()
            .iter()
            .all(|cmd| !matches!(cmd, PlatformCommand::RunPlan(_))));
    }

    #[test]
    fn lock_key_auto_sync_is_disabled_by_default() {
        let mut harness = Harness::new();
        assert!(!harness.app.config.control.sync_lock_keys_on_control);
        harness.backend().host_leds = Some(kvm_core::LedState::from_raw(0b001));
        harness.make_ready();
        harness.push(PlatformEvent::Reply(Reply::LedState(
            kvm_core::LedState::from_raw(0b010),
        )));
        harness.frame(Vec::new());
        assert!(harness
            .commands()
            .iter()
            .all(|cmd| !matches!(cmd, PlatformCommand::RunPlan(_))));
    }
}
