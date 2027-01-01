//! Modal dialogs; while one is open remote control pauses, so local typing cannot leak to the target.

use egui::{Context, CornerRadius, FontId, RichText, Stroke, Ui, Vec2};
use kvm_core::config::{
    Config, LanguagePref, MigrationReport, MouseModePref, RecordingFormatPref, ReleaseKey,
    ScreenshotAction, ThemePref, VideoFormatPref, VideoPrefs, MAX_PRESETS, PANEL_WIDTH_MAX,
    PANEL_WIDTH_MIN, RELATIVE_SENSITIVITY_MAX, RELATIVE_SENSITIVITY_MIN,
};
use kvm_core::plan::{
    PlanPlayer, SendPlan, MAX_TEXT_CHARS, SLOW_TEXT_KEY_GAP, SLOW_TEXT_KEY_HOLD, TEXT_KEY_GAP,
    TEXT_KEY_HOLD,
};
use kvm_core::protocol::modifier;
use kvm_core::shortcut::{Chord, Preset, MAX_CHORD_KEYS};
use kvm_core::text::{self, UnsupportedChar};
use kvm_core::{
    geometry::DisplayMode, MouseConfigFlags, MouseTopology, PhysicalKey, UsbSwitchMode,
};

use crate::app::KvmApp;
use crate::commands::PlatformCommand;
use crate::i18n::Lang;
use crate::input::{self, modifier_mask};
use crate::state::{Tone, VideoDevice};
use crate::theme::{Palette, Theme};
use crate::widgets::{self, Icon};

#[derive(Debug, Default)]
pub enum Dialog {
    #[default]
    None,
    Settings(Box<SettingsState>),
    TextInput(Box<TextInputState>),
    CustomChord(Box<ChordState>),
    /// Selection lives in the dialog state; `None` until the current mode is known.
    UsbSwitch {
        selected: Option<UsbSwitchMode>,
    },
    Leds,
    ImportReport(ImportReportState),
    ConfirmMcuReset,
}

impl Dialog {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn blocks_input(&self) -> bool {
        self.is_open()
    }

    /// While recording a chord the dialog owns `Esc`; cancelling must not close the window.
    pub fn captures_keys(&self) -> bool {
        match self {
            Self::CustomChord(_) => true,
            Self::Settings(state) => state.capturing.is_some(),
            _ => false,
        }
    }

    pub fn cancel_capture(&mut self) {
        match self {
            Self::CustomChord(state) => state.chord = Chord::default(),
            Self::Settings(state) => state.capturing = None,
            _ => {}
        }
    }

    pub fn title(&self, l: Lang) -> &'static str {
        match self {
            Self::None => "",
            Self::Settings(_) => l.t("Settings"),
            Self::TextInput(_) => l.t("Send text"),
            Self::CustomChord(_) => l.t("Custom chord"),
            Self::UsbSwitch { .. } => l.t("USB data switch"),
            Self::Leds => l.t("Keyboard LEDs"),
            Self::ImportReport(_) => l.t("Configuration imported"),
            Self::ConfirmMcuReset => l.t("Reboot MCU"),
        }
    }
}

/// Draft config edited by the settings dialog; applied only on Apply.
#[derive(Debug)]
pub struct SettingsState {
    pub draft: Config,
    pub capturing: Option<usize>,
    pub topology: MouseTopology,
    pub strict_boot_3byte: bool,
    pub persist_topology: bool,
    topology_synced: bool,
}

impl SettingsState {
    pub fn new(config: &Config) -> Self {
        Self {
            draft: config.clone(),
            capturing: None,
            topology: MouseTopology::Dual,
            strict_boot_3byte: false,
            persist_topology: false,
            topology_synced: false,
        }
    }
}

#[derive(Debug)]
pub struct TextInputState {
    pub text: String,
    pub unsupported: Vec<UnsupportedChar>,
    /// Slow pace for BIOS/UEFI and old systems that drop reports closer than ~30 ms.
    pub slow: bool,
    /// Invert Shift on ASCII letters when the target reports Caps Lock ON.
    pub compensate_caps_lock: bool,
}

impl Default for TextInputState {
    fn default() -> Self {
        Self {
            text: String::new(),
            unsupported: Vec::new(),
            slow: false,
            compensate_caps_lock: true,
        }
    }
}

impl TextInputState {
    pub fn set_text(&mut self, text: String) {
        self.unsupported = text::precheck(&text);
        self.text = text;
    }

    pub fn refresh(&mut self) {
        self.unsupported = text::precheck(&self.text);
    }

    /// Whitespace-only text is allowed: Space, Tab and Enter matter to a remote BIOS or prompt.
    pub fn is_sendable(&self) -> bool {
        !self.text.is_empty()
            && self.unsupported.is_empty()
            && text::normalized_chars(&self.text).len() <= MAX_TEXT_CHARS
    }

    pub fn plan(&self, target_caps_lock: bool) -> Result<SendPlan, kvm_core::TextPlanError> {
        let (hold, gap) = if self.slow {
            (SLOW_TEXT_KEY_HOLD, SLOW_TEXT_KEY_GAP)
        } else {
            (TEXT_KEY_HOLD, TEXT_KEY_GAP)
        };
        let compensate = self.compensate_caps_lock && target_caps_lock;
        SendPlan::typing_with_options(&self.text, hold, gap, compensate)
    }
}

/// Banner shown above the text box when Caps Lock is ON on the target computer.
fn caps_lock_notice(
    led: Option<kvm_core::protocol::LedState>,
    compensate: bool,
    l: Lang,
) -> Option<(Tone, &'static str)> {
    let led = led?;
    if !led.caps_lock() {
        return None;
    }
    if compensate {
        Some((
            Tone::Accent,
            l.t("Caps Lock is ON in the controlled computer: letter case will be compensated automatically."),
        ))
    } else {
        Some((
            Tone::Warning,
            l.t("Caps Lock is ON in the controlled computer: typed letters will arrive with inverted case."),
        ))
    }
}

#[derive(Debug, Default)]
pub struct ChordState {
    pub chord: Chord,
}

#[derive(Debug, Clone)]
pub struct ImportReportState {
    pub report: MigrationReport,
}

impl KvmApp {
    pub(crate) fn draw_dialogs(&mut self, ctx: &Context) {
        if !self.dialog.is_open() {
            return;
        }
        let palette = self.theme.palette;
        let mut dialog = std::mem::take(&mut self.dialog);
        let mut close = false;
        // A recording dialog owns `Esc`; also drop the event so it cannot be recorded into the chord.
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let recording = dialog.captures_keys();
        if escape && recording {
            ctx.input_mut(|input| {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Escape,
                            ..
                        }
                    )
                });
            });
            dialog.cancel_capture();
        }
        let response = egui::Modal::new(egui::Id::unique("kvm-dialog"))
            .frame(crate::theme::window_frame(&palette))
            .show(ctx, |ui| {
                ui.set_max_width(560.0);
                ui.set_min_width(480.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(dialog.title(self.lang()))
                            .font(egui::FontId::new(17.0, Theme::display_family()))
                            .color(palette.text),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(
                            ui,
                            &self.theme,
                            Icon::Close,
                            self.t("Close"),
                            false,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                widgets::hairline(ui, &palette);
                ui.add_space(8.0);
                match &mut dialog {
                    Dialog::None => {}
                    Dialog::Settings(state) => self.settings_body(ui, ctx, state, &mut close),
                    Dialog::TextInput(state) => self.text_input_body(ui, state, &mut close),
                    Dialog::CustomChord(state) => self.custom_chord_body(ui, state, &mut close),
                    Dialog::UsbSwitch { selected } => {
                        self.usb_switch_body(ui, selected, &mut close)
                    }
                    Dialog::Leds => self.led_body(ui, &mut close),
                    Dialog::ImportReport(state) => self.import_report_body(ui, state, &mut close),
                    Dialog::ConfirmMcuReset => self.confirm_mcu_body(ui, &mut close),
                }
            });

        // `Modal::should_close` also reports Escape; while recording, Escape only cancels.
        let escape_closes = escape && !recording;
        let modal_closes = response.should_close() && !(escape && recording);
        if (escape_closes || modal_closes) && self.dialog_was_open {
            close = true;
        }
        if !close {
            self.dialog = dialog;
        }
    }

    fn settings_body(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        state: &mut SettingsState,
        close: &mut bool,
    ) {
        let palette = self.theme.palette;
        let theme = self.theme;
        let devices = self.video_devices.clone();
        // Two cards can report the same name, so the dropdown label must disambiguate them.
        let device_rows: Vec<(VideoDevice, String)> = devices
            .iter()
            .map(|device| (device.clone(), self.device_label(device)))
            .collect();
        let current_device = state
            .draft
            .video
            .device_name
            .as_deref()
            .and_then(|name| {
                devices
                    .iter()
                    .find(|device| {
                        device.name == name && state.draft.video.device_index == Some(device.index)
                    })
                    .or_else(|| devices.iter().find(|device| device.name == name))
            })
            .map(|device| self.device_label(device));
        let modes = self.video_modes.clone();
        let modes_device = self.video_modes_device;
        let modes_pending = self.video_modes_pending;
        let running = self.video_info.clone();
        let measured_fps = self.frame.fps;
        if !state.topology_synced {
            if let Some(status) = self.mouse_status {
                state.topology = status.topology;
                state.strict_boot_3byte = status.flags.strict_3byte();
            }
            state.topology_synced = true;
        }
        // Filled while drawing; the scan is dispatched after the dialog, so no list borrow lives.
        let mut scan_device: Option<VideoDevice> = None;
        egui::ScrollArea::vertical()
            .max_height(470.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                widgets::section_heading(ui, &theme, self.t("Video"), None);
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.border_soft))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Device")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let current = current_device
                                        .clone()
                                        .unwrap_or_else(|| self.t("Not selected").to_string());
                                    egui::ComboBox::from_id_salt("settings-device")
                                        .selected_text(RichText::new(current).color(palette.text))
                                        .width(280.0)
                                        .show_ui(ui, |ui| {
                                            for (device, label) in &device_rows {
                                                let selected =
                                                    state.draft.video.device_name.as_deref()
                                                        == Some(device.name.as_str())
                                                        && match state.draft.video.device_index {
                                                            Some(index) => {
                                                                index == device.index
                                                                    || !device_rows.iter().any(
                                                                        |(other, _)| {
                                                                            other.name
                                                                                == device.name
                                                                                && other.index
                                                                                    == index
                                                                        },
                                                                    )
                                                            }
                                                            None => true,
                                                        };
                                                if ui.selectable_label(selected, label).clicked() {
                                                    state.draft.video.device_name =
                                                        Some(device.name.clone());
                                                    state.draft.video.device_index =
                                                        Some(device.index);
                                                    scan_device = Some(device.clone());
                                                }
                                            }
                                            if devices.is_empty() {
                                                ui.label(
                                                    RichText::new(
                                                        self.t("No capture device found"),
                                                    )
                                                    .color(palette.text_dim),
                                                );
                                            }
                                        });
                                },
                            );
                        });
                        ui.add_space(4.0);
                        let selected_index = state.draft.video.device_index.or_else(|| {
                            devices
                                .iter()
                                .find(|device| {
                                    state.draft.video.device_name.as_deref()
                                        == Some(device.name.as_str())
                                })
                                .map(|device| device.index)
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Mode")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let label = mode_label(&state.draft.video, self.lang());
                                    egui::ComboBox::from_id_salt("settings-mode")
                                        .selected_text(RichText::new(label).color(palette.text))
                                        .width(268.0)
                                        .show_ui(ui, |ui| {
                                            let highest = state.draft.video.width == 0
                                                || state.draft.video.height == 0;
                                            if ui
                                                .selectable_label(
                                                    highest,
                                                    self.t("Highest available"),
                                                )
                                                .clicked()
                                            {
                                                state.draft.video.width = 0;
                                                state.draft.video.height = 0;
                                                state.draft.video.fps = 0;
                                            }
                                            for mode in &modes {
                                                let selected = !highest
                                                    && state.draft.video.width == mode.width
                                                    && state.draft.video.height == mode.height
                                                    && state.draft.video.fps == mode.fps;
                                                if ui
                                                    .selectable_label(selected, mode.full_label())
                                                    .clicked()
                                                {
                                                    state.draft.video.width = mode.width;
                                                    state.draft.video.height = mode.height;
                                                    state.draft.video.fps = mode.fps;
                                                }
                                            }
                                            if modes.is_empty() {
                                                let note = if modes_pending
                                                    && modes_device == selected_index
                                                {
                                                    self.t("Reading the device's modes…")
                                                } else if selected_index.is_some() {
                                                    self.t("This device reported no modes")
                                                } else {
                                                    self.t("Select a capture device first")
                                                };
                                                ui.label(
                                                    RichText::new(note)
                                                        .color(palette.text_dim)
                                                        .size(11.0),
                                                );
                                            }
                                        });
                                },
                            );
                        });
                        if modes_device != selected_index && !modes.is_empty() {
                            ui.label(
                                RichText::new(self.t("That mode list belongs to another device"))
                                    .font(egui::FontId::proportional(10.5))
                                    .color(palette.text_dim),
                            );
                        }
                        if let Some(info) = &running {
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(self.t("Running now"))
                                        .font(egui::FontId::proportional(10.5))
                                        .color(palette.text_dim),
                                );
                                let measured = measured_fps.round() as u32;
                                let text = if measured > 0 {
                                    format!(
                                        "{} · {} fps · {}",
                                        info.actual.resolution_label(),
                                        measured,
                                        info.format
                                    )
                                } else {
                                    format!("{} · {}", info.actual.resolution_label(), info.format)
                                };
                                ui.label(
                                    RichText::new(text)
                                        .font(egui::FontId::monospace(10.5))
                                        .color(palette.success),
                                );
                            });
                        }
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Format")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if self.capabilities.video_format_selection {
                                        for format in VideoFormatPref::ALL {
                                            if ui
                                                .selectable_label(
                                                    state.draft.video.format == format,
                                                    self.t(format.label()),
                                                )
                                                .clicked()
                                            {
                                                state.draft.video.format = format;
                                            }
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(self.t("Browser negotiated"))
                                                .font(egui::FontId::proportional(11.0))
                                                .color(palette.text_dim),
                                        );
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Scaling")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for mode in DisplayMode::ALL {
                                        if ui
                                            .selectable_label(
                                                state.draft.video.display == mode,
                                                self.t(mode.label()),
                                            )
                                            .clicked()
                                        {
                                            state.draft.video.display = mode;
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.checkbox(
                            &mut state.draft.video.autoconnect,
                            RichText::new(self.t("Connect the capture device on start"))
                                .color(palette.text_muted),
                        );
                    });

                if self.capabilities.audio_monitoring {
                    ui.add_space(10.0);
                    let audio_status = if self.audio_state.active {
                        self.t("Monitoring")
                    } else {
                        self.t("Muted")
                    };
                    widgets::section_heading(ui, &theme, self.t("Audio"), Some(audio_status));
                    let audio_devices = self.audio_devices.clone();
                    egui::Frame::NONE
                        .fill(palette.surface)
                        .stroke(egui::Stroke::new(1.0, palette.border_soft))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(self.t("Audio device")).color(palette.text_muted),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let current =
                                            state.draft.audio.device_name.clone().unwrap_or_else(
                                                || self.t("Auto (match capture card)").to_string(),
                                            );
                                        egui::ComboBox::from_id_salt("settings-audio-device")
                                            .selected_text(
                                                RichText::new(current).color(palette.text),
                                            )
                                            .width(268.0)
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_label(
                                                        state.draft.audio.device_name.is_none(),
                                                        self.t("Auto (match capture card)"),
                                                    )
                                                    .clicked()
                                                {
                                                    state.draft.audio.device_name = None;
                                                }
                                                for device in &audio_devices {
                                                    let selected =
                                                        state.draft.audio.device_name.as_deref()
                                                            == Some(device.name.as_str());
                                                    if ui
                                                        .selectable_label(selected, &device.name)
                                                        .clicked()
                                                    {
                                                        state.draft.audio.device_name =
                                                            Some(device.name.clone());
                                                    }
                                                }
                                                if audio_devices.is_empty() {
                                                    ui.label(
                                                        RichText::new(
                                                            self.t("No audio input device found"),
                                                        )
                                                        .color(palette.text_dim),
                                                    );
                                                }
                                            });
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(self.t("Monitoring volume"))
                                        .color(palette.text_muted),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let mut percent =
                                            (state.draft.audio.volume * 100.0).round();
                                        if widgets::value_slider(
                                            ui,
                                            &theme,
                                            &mut percent,
                                            0.0..=100.0,
                                            widgets::SliderFormat {
                                                suffix: "%",
                                                decimals: 0,
                                                step: Some(1.0),
                                                drag_speed: 0.5,
                                            },
                                        )
                                        .changed()
                                        {
                                            state.draft.audio.volume =
                                                (percent / 100.0).clamp(0.0, 1.0);
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    self.t(
                                        "Capture audio starts muted by default. Use the toolbar \
                                     speaker button to listen.",
                                    ),
                                )
                                .font(egui::FontId::proportional(10.5))
                                .color(palette.text_dim),
                            );
                        });
                }

                ui.add_space(10.0);

                widgets::section_heading(ui, &theme, self.t("Capture & Recording"), None);
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.border_soft))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(self.t("Screenshot click")).color(palette.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::ComboBox::from_id_salt("settings-screenshot-action")
                                        .selected_text(
                                            self.t(state.draft.capture.screenshot_action.label()),
                                        )
                                        .width(220.0)
                                        .show_ui(ui, |ui| {
                                            for action in ScreenshotAction::ALL {
                                                if ui
                                                    .selectable_label(
                                                        state.draft.capture.screenshot_action
                                                            == action,
                                                        self.t(action.label()),
                                                    )
                                                    .clicked()
                                                {
                                                    state.draft.capture.screenshot_action = action;
                                                }
                                            }
                                        });
                                },
                            );
                        });

                        if self.capabilities.capture_directory {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(self.t("Save folder")).color(palette.text_muted),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if small_button(ui, &theme, self.t("Open")).clicked() {
                                            self.backend_send(
                                                PlatformCommand::OpenCaptureDirectory {
                                                    save_dir: state.draft.capture.save_dir.clone(),
                                                },
                                            );
                                        }
                                        if state.draft.capture.save_dir.is_some()
                                            && small_button(ui, &theme, self.t("Reset")).clicked()
                                        {
                                            state.draft.capture.save_dir = None;
                                        }
                                        if small_button(ui, &theme, self.t("Choose…")).clicked() {
                                            self.pick_capture_directory();
                                        }
                                    },
                                );
                            });
                            let dir_text = state
                                .draft
                                .capture
                                .save_dir
                                .as_deref()
                                .unwrap_or(self.t("Default (Pictures/KVM-Card)"));
                            ui.label(
                                RichText::new(dir_text)
                                    .font(egui::FontId::monospace(10.5))
                                    .color(palette.text_dim),
                            );
                        }

                        if self.capabilities.video_recording {
                            ui.add_space(6.0);
                            widgets::hairline(ui, &palette);
                            ui.add_space(4.0);
                            ui.checkbox(
                                &mut state.draft.capture.record_audio,
                                RichText::new(self.t("Include capture audio when recording"))
                                    .color(palette.text_muted),
                            );
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(self.t("Recording format"))
                                        .color(palette.text_muted),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if self.capabilities.recording_format_selection {
                                            for format in RecordingFormatPref::ALL.into_iter().rev()
                                            {
                                                if ui
                                                    .selectable_label(
                                                        state.draft.capture.recording_format
                                                            == format,
                                                        self.t(format.label()),
                                                    )
                                                    .clicked()
                                                {
                                                    state.draft.capture.recording_format = format;
                                                }
                                            }
                                        } else {
                                            ui.label(
                                                RichText::new("MP4 (H.264 / AAC)")
                                                    .font(egui::FontId::proportional(11.0))
                                                    .color(palette.text_dim),
                                            );
                                        }
                                    },
                                );
                            });
                            ui.add_space(2.0);
                            let note = if self.capabilities.capture_directory {
                                self.t("Quick screenshots and recordings are saved automatically \
                                     without a dialog into the folder above.")
                            } else {
                                self.t(
                                    "Recordings use the browser's native MediaRecorder and export \
                                     as MP4 or WebM when stopped.",
                                )
                            };
                            ui.label(
                                RichText::new(note)
                                    .font(egui::FontId::proportional(10.5))
                                    .color(palette.text_dim),
                            );
                        }
                    });

                ui.add_space(10.0);

                widgets::section_heading(ui, &self.theme, self.t("Control"), None);
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.border_soft))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(self.t("Stop control key")).color(palette.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::ComboBox::from_id_salt("release-key")
                                        .selected_text(
                                            self.t(state.draft.control.release_key.label()),
                                        )
                                        .width(160.0)
                                        .show_ui(ui, |ui| {
                                            for key in ReleaseKey::ALL {
                                                if ui
                                                    .selectable_label(
                                                        state.draft.control.release_key == key,
                                                        self.t(key.label()),
                                                    )
                                                    .clicked()
                                                {
                                                    state.draft.control.release_key = key;
                                                }
                                            }
                                        });
                                },
                            );
                        });
                        ui.checkbox(
                            &mut state.draft.control.start_control_on_connect,
                            RichText::new(self.t("Start control when the video connects"))
                                .color(palette.text_muted),
                        );
                        ui.checkbox(
                            &mut state.draft.control.release_on_focus_loss,
                            RichText::new(self.t("Release keys when the window loses focus"))
                                .color(palette.text_muted),
                        );
                        ui.checkbox(
                            &mut state.draft.control.ignore_auto_repeat,
                            RichText::new(self.t("Ignore OS auto repeat"))
                                .color(palette.text_muted),
                        );
                        ui.checkbox(
                            &mut state.draft.control.sync_lock_keys_on_control,
                            RichText::new(
                                self.t("Sync Caps / Num Lock with this computer on control"),
                            )
                            .color(palette.text_muted),
                        );
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Mouse mode")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for pref in MouseModePref::ALL.into_iter().rev() {
                                        if ui
                                            .selectable_label(
                                                state.draft.control.mouse_mode == pref,
                                                self.t(pref.label()),
                                            )
                                            .clicked()
                                        {
                                            state.draft.control.mouse_mode = pref;
                                        }
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(self.t("Relative sensitivity"))
                                    .color(palette.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    widgets::value_slider(
                                        ui,
                                        &self.theme,
                                        &mut state.draft.control.relative_sensitivity,
                                        RELATIVE_SENSITIVITY_MIN..=RELATIVE_SENSITIVITY_MAX,
                                        widgets::SliderFormat {
                                            suffix: "×",
                                            decimals: 2,
                                            step: Some(0.05),
                                            drag_speed: 0.01,
                                        },
                                    );
                                },
                            );
                        });
                        ui.label(
                            RichText::new(self.t(
                                "Auto uses absolute coordinates on the desktop and switches to \
                                 a locked relative pointer when the target enters BIOS/UEFI Boot \
                                 protocol. Relative mode also works without video.",
                            ))
                            .font(egui::FontId::proportional(10.5))
                            .color(palette.text_dim),
                        );
                        ui.add_space(6.0);
                        widgets::hairline(ui, &palette);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(self.t("Controlled USB topology"))
                                    .color(palette.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::ComboBox::from_id_salt("mouse-topology")
                                        .selected_text(self.t(state.topology.label()))
                                        .width(210.0)
                                        .show_ui(ui, |ui| {
                                            for topology in MouseTopology::ALL {
                                                if ui
                                                    .selectable_label(
                                                        state.topology == topology,
                                                        self.t(topology.label()),
                                                    )
                                                    .clicked()
                                                {
                                                    state.topology = topology;
                                                }
                                            }
                                        });
                                },
                            );
                        });
                        ui.checkbox(
                            &mut state.strict_boot_3byte,
                            RichText::new(
                                self.t("Boot mode sends exactly 3 bytes (legacy BIOS workaround)"),
                            )
                            .color(palette.text_muted),
                        );
                        ui.checkbox(
                            &mut state.persist_topology,
                            RichText::new(self.t("Remember the topology on the card"))
                                .color(palette.text_muted),
                        );
                        ui.horizontal(|ui| {
                            let current = self.mouse_status.map(|status| status.topology);
                            let strict_differs = self.mouse_status.is_none_or(|status| {
                                status.flags.strict_3byte() != state.strict_boot_3byte
                            });
                            let needs_apply = current != Some(state.topology) || strict_differs;
                            let detail = if self.mouse_topology_busy {
                                self.t("re-enumerating the controlled USB…").to_string()
                            } else if let Some(status) = self.mouse_status {
                                self.lang().current_target_mouse(
                                    self.t(status.topology.label()),
                                    self.t(status.mouse_protocol.label()),
                                )
                            } else {
                                self.t("Current topology is unknown").to_string()
                            };
                            ui.label(
                                RichText::new(detail)
                                    .font(egui::FontId::proportional(10.5))
                                    .color(palette.text_dim),
                            );
                            if needs_apply
                                && widgets::secondary_button(
                                    ui,
                                    &self.theme,
                                    self.t("Apply topology"),
                                )
                                .clicked()
                            {
                                let flags = MouseConfigFlags::for_set(
                                    state.strict_boot_3byte,
                                    state.persist_topology,
                                );
                                self.apply_mouse_topology(state.topology, flags);
                            }
                        });
                        ui.label(
                            RichText::new(self.t(
                                "Every key here is observed as a physical key, including the \
                                 right Ctrl key. Moving the pointer off the video also stops \
                                 forwarding.",
                            ))
                            .font(egui::FontId::proportional(10.5))
                            .color(palette.text_dim),
                        );
                    });

                ui.add_space(10.0);

                widgets::section_heading(
                    ui,
                    &self.theme,
                    self.t("Shortcut presets"),
                    Some(&self.lang().slots(state.draft.presets.len())),
                );
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.border_soft))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        let mut remove_preset: Option<usize> = None;
                        let mut clear_preset: Option<usize> = None;
                        for (index, preset) in state.draft.presets.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut preset.name)
                                        .desired_width(150.0)
                                        .hint_text(self.t("Name")),
                                );
                                let capturing = state.capturing == Some(index);
                                let label = if capturing {
                                    self.t("Press keys…").to_string()
                                } else {
                                    crate::i18n::chord_label(self.lang(), &preset.chord)
                                };
                                ui.label(
                                    RichText::new(label)
                                        .font(egui::FontId::monospace(12.0))
                                        .color(if capturing {
                                            palette.accent
                                        } else {
                                            palette.text_muted
                                        }),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if widgets::icon_button(
                                            ui,
                                            &self.theme,
                                            Icon::Close,
                                            self.t("Delete this preset"),
                                            false,
                                        )
                                        .clicked()
                                        {
                                            remove_preset = Some(index);
                                        }
                                        if small_button(ui, &self.theme, self.t("Clear")).clicked()
                                        {
                                            clear_preset = Some(index);
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(self.t("Capture"))
                                                        .color(palette.text)
                                                        .small(),
                                                )
                                                .fill(palette.canvas)
                                                .corner_radius(egui::CornerRadius::same(6)),
                                            )
                                            .clicked()
                                        {
                                            state.capturing =
                                                if capturing { None } else { Some(index) };
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(index) = clear_preset {
                            if let Some(preset) = state.draft.presets.get_mut(index) {
                                preset.chord = Chord::default();
                            }
                        }
                        if let Some(index) = remove_preset {
                            state.draft.presets.remove(index);
                            state.capturing = None;
                        }
                        if let Some(index) = state
                            .capturing
                            .filter(|index| *index < state.draft.presets.len())
                        {
                            egui::Frame::NONE
                                .fill(palette.canvas)
                                .stroke(egui::Stroke::new(1.0, palette.border_soft))
                                .corner_radius(egui::CornerRadius::same(8))
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let name = state.draft.presets[index].name.clone();
                                        ui.label(
                                            RichText::new(self.lang().recording(&name))
                                                .font(egui::FontId::proportional(11.5))
                                                .color(palette.text_muted),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if widgets::secondary_button(
                                                    ui,
                                                    &self.theme,
                                                    self.t("Done"),
                                                )
                                                .clicked()
                                                {
                                                    state.capturing = None;
                                                }
                                            },
                                        );
                                    });
                                    if let Some(preset) = state.draft.presets.get_mut(index) {
                                        capture_chord_keys(ui, &mut preset.chord);
                                        screen_key_pad(
                                            ui,
                                            &self.theme,
                                            &mut preset.chord,
                                            self.lang(),
                                        );
                                    }
                                });
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let can_add = state.draft.presets.len() < MAX_PRESETS;
                            let add = egui::Button::new(
                                RichText::new(self.t("Add preset"))
                                    .color(palette.text)
                                    .small(),
                            )
                            .fill(palette.canvas)
                            .corner_radius(egui::CornerRadius::same(6));
                            if ui.add_enabled(can_add, add).clicked() {
                                let number = state.draft.presets.len() + 1;
                                state.draft.presets.push(Preset::new(
                                    self.lang().preset(number),
                                    Chord::default(),
                                ));
                                state.capturing = Some(state.draft.presets.len() - 1);
                            }
                            if widgets::secondary_button(
                                ui,
                                &self.theme,
                                self.t("Reset to defaults"),
                            )
                            .clicked()
                            {
                                state.draft.presets = kvm_core::shortcut::default_presets();
                                state.capturing = None;
                            }
                        });
                    });

                ui.add_space(10.0);

                widgets::section_heading(ui, &self.theme, self.t("Interface"), None);
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.border_soft))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Theme")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for theme in ThemePref::ALL {
                                        if ui
                                            .selectable_label(
                                                state.draft.interface.theme == theme,
                                                self.t(theme.label()),
                                            )
                                            .clicked()
                                        {
                                            state.draft.interface.theme = theme;
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.t("Language")).color(palette.text_muted));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for language in LanguagePref::ALL.into_iter().rev() {
                                        if ui
                                            .selectable_label(
                                                self.config.interface.language == language,
                                                language.label(),
                                            )
                                            .clicked()
                                        {
                                            state.draft.interface.language = language;
                                            self.set_language(language);
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(self.t("Panel width")).color(palette.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    widgets::value_slider(
                                        ui,
                                        &self.theme,
                                        &mut state.draft.interface.panel_width,
                                        PANEL_WIDTH_MIN..=PANEL_WIDTH_MAX,
                                        widgets::SliderFormat {
                                            suffix: " px",
                                            decimals: 0,
                                            step: Some(1.0),
                                            drag_speed: 1.0,
                                        },
                                    );
                                },
                            );
                        });
                        ui.checkbox(
                            &mut state.draft.interface.show_panel,
                            RichText::new(self.t("Show control panel")).color(palette.text_muted),
                        );
                    });
            });

        if let Some(device) = scan_device {
            self.request_modes(device.index, device.name);
        }

        ui.add_space(10.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(self.t("Configuration file"))
                    .color(palette.text_dim)
                    .size(11.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::secondary_button(ui, &self.theme, self.t("Export JSON…")).clicked() {
                    self.backend_send(PlatformCommand::ExportJsonConfig(Box::new(
                        state.draft.clone(),
                    )));
                }
                if widgets::secondary_button(ui, &self.theme, self.t("Import JSON…")).clicked() {
                    self.backend_send(PlatformCommand::ImportJsonConfig);
                    *close = true;
                }
            });
        });
        ui.add_space(6.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Cancel")).clicked() {
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::primary_button(ui, &self.theme, self.t("Apply")).clicked() {
                    if let Err(error) = state.draft.validate() {
                        self.notify(Tone::Danger, error.to_string());
                    } else {
                        self.apply_settings(ctx, std::mem::take(&mut state.draft));
                        *close = true;
                    }
                }
            });
        });
    }

    fn apply_settings(&mut self, ctx: &Context, draft: Config) {
        let old = self.config.clone();
        let video_changed = old.video.width != draft.video.width
            || old.video.height != draft.video.height
            || old.video.fps != draft.video.fps
            || old.video.format != draft.video.format
            || old.video.device_name != draft.video.device_name
            || old.video.device_index != draft.video.device_index;
        let audio_changed = old.audio != draft.audio;
        self.config = draft;
        self.apply_theme(ctx);
        // The user chose these values, so they may replace a config that failed to parse at startup.
        self.save_config_explicit();
        if video_changed && self.video_state.is_ready() {
            if let Some(device) = self.preferred_device() {
                self.connect_video(device);
            }
        }
        if audio_changed {
            self.sync_audio_settings();
        }
        self.notify(Tone::Success, self.t("Settings applied"));
    }

    fn text_input_body(&mut self, ui: &mut Ui, state: &mut TextInputState, close: &mut bool) {
        let palette = self.theme.palette;
        if let Some((tone, note)) =
            caps_lock_notice(self.led, state.compensate_caps_lock, self.lang())
        {
            let color = palette.state_color(tone);
            let marker = if tone == Tone::Warning { "!" } else { "i" };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(marker).color(color).strong());
                ui.label(RichText::new(note).color(color).size(12.0).strong());
            });
            ui.add_space(6.0);
        }
        ui.label(
            RichText::new(self.t(
                "Characters are typed on a US layout. Newlines send Enter; everything else is \
                 pre-checked before the first report is sent.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(6.0);
        let response = ui.add(
            egui::TextEdit::multiline(&mut state.text)
                .desired_rows(8)
                .desired_width(f32::INFINITY)
                .font(egui::TextStyle::Monospace)
                .hint_text(self.t("Text to type on the remote computer")),
        );
        if response.changed() {
            state.refresh();
        }
        ui.add_space(6.0);

        if !state.unsupported.is_empty() {
            let preview: Vec<String> = state
                .unsupported
                .iter()
                .take(6)
                .map(|item| item.to_string())
                .collect();
            ui.label(
                RichText::new(
                    self.lang()
                        .untypable(state.unsupported.len(), &preview.join(", ")),
                )
                .color(palette.danger)
                .size(12.0),
            );
        } else if !state.text.is_empty() {
            let count = text::normalized_chars(&state.text).len();
            if count > MAX_TEXT_CHARS {
                ui.label(
                    RichText::new(self.lang().too_long(count, MAX_TEXT_CHARS))
                        .color(palette.danger)
                        .size(12.0),
                );
            } else {
                ui.label(
                    RichText::new(self.lang().supported_chars(count))
                        .color(palette.text_dim)
                        .size(12.0),
                );
            }
        }

        ui.add_space(4.0);
        ui.checkbox(
            &mut state.slow,
            RichText::new(self.t("Slow pace (for BIOS/UEFI and legacy systems)"))
                .color(palette.text_muted)
                .size(12.0),
        );
        ui.checkbox(
            &mut state.compensate_caps_lock,
            RichText::new(self.t("Auto-compensate when target Caps Lock is ON"))
                .color(palette.text_muted)
                .size(12.0),
        );

        let busy = self.task.shows_progress();
        if busy {
            ui.add_space(6.0);
            ui.add(
                egui::ProgressBar::new(self.task.progress())
                    .show_percentage()
                    .text(format!("{} / {}", self.task.sent, self.task.total)),
            );
        } else if let Some(message) = &self.task.last_message {
            ui.add_space(4.0);
            ui.label(RichText::new(message).color(palette.text_dim).size(11.0));
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Paste")).clicked() {
                self.backend_send(PlatformCommand::ReadClipboard);
            }
            if widgets::secondary_button(ui, &self.theme, self.t("Clear")).clicked() {
                state.set_text(String::new());
            }
        });
        ui.add_space(6.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Close")).clicked() {
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enabled = state.is_sendable() && !busy;
                if busy {
                    if widgets::danger_button(ui, &self.theme, self.t("Cancel task")).clicked() {
                        self.cancel_task();
                    }
                } else if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(
                            RichText::new(self.t("Send")).color(egui::Color32::WHITE),
                        )
                        .fill(if enabled {
                            palette.accent
                        } else {
                            palette.surface_active
                        })
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::vec2(92.0, 32.0)),
                    )
                    .clicked()
                {
                    let target_caps = self.led.is_some_and(|led| led.caps_lock());
                    match state.plan(target_caps) {
                        // Keep the dialog open: its progress bar and cancel button only exist while it is.
                        Ok(plan) => self.run_plan(plan),
                        Err(error) => {
                            self.notify(Tone::Danger, self.lang().text_plan_error(&error))
                        }
                    }
                }
            });
        });
        // Keep the draft so reopening "Send text…" preserves text that was never sent.
        self.text_draft = state.text.clone();
    }

    fn custom_chord_body(&mut self, ui: &mut Ui, state: &mut ChordState, close: &mut bool) {
        let palette = self.theme.palette;
        ui.label(
            RichText::new(self.t(
                "Press the keys you want to send; modifiers are captured as modifiers. Use the \
                 key pad for combinations Windows would intercept. Esc clears the chord.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(10.0);

        let chord_label = crate::i18n::chord_label(self.lang(), &state.chord);
        egui::Frame::NONE
            .fill(palette.canvas)
            .stroke(egui::Stroke::new(1.0, palette.border_soft))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(14, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(&chord_label)
                            .font(egui::FontId::new(20.0, Theme::display_family()))
                            .color(if state.chord.is_empty() {
                                palette.text_dim
                            } else {
                                palette.accent
                            }),
                    );
                    ui.label(
                        RichText::new(
                            self.lang()
                                .chord_modifiers(state.chord.modifiers, state.chord.keys.len()),
                        )
                        .font(egui::FontId::monospace(11.0))
                        .color(palette.text_dim),
                    );
                });
            });

        // Capture physical presses into the chord; the pad adds keys the host would intercept.
        capture_chord_keys(ui, &mut state.chord);
        screen_key_pad(ui, &self.theme, &mut state.chord, self.lang());

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Clear")).clicked() {
                *state = ChordState::default();
            }
        });
        ui.add_space(6.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Close")).clicked() {
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enabled = !state.chord.is_empty() && self.hid_state.is_ready();
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(
                            RichText::new(self.t("Send")).color(egui::Color32::WHITE),
                        )
                        .fill(if enabled {
                            palette.accent
                        } else {
                            palette.surface_active
                        })
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::vec2(92.0, 32.0)),
                    )
                    .clicked()
                {
                    let plan = SendPlan::press_release(
                        crate::i18n::chord_label(self.lang(), &state.chord),
                        state.chord.payload(),
                    );
                    self.run_plan(plan);
                    *close = true;
                }
            });
        });
    }

    fn usb_switch_body(
        &mut self,
        ui: &mut Ui,
        selected: &mut Option<UsbSwitchMode>,
        close: &mut bool,
    ) {
        let palette = self.theme.palette;
        if let Some(error) = &self.usb.error {
            ui.label(RichText::new(error).color(palette.danger).size(12.0));
            ui.add_space(6.0);
        }
        ui.label(
            RichText::new(self.t(
                "Switches the board's shared USB data port (for example a flash drive) between \
                 this computer (Host), the controlled one (Target), or neither. The emulated \
                 keyboard and mouse always stay connected to the controlled computer. The \
                 switch is confirmed with a follow-up query.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(10.0);

        if let Some(mode) = self.usb.mode() {
            ui.label(
                RichText::new(self.lang().usb_path(self.t(mode.label())))
                    .color(palette.text_dim)
                    .size(11.0),
            );
            ui.add_space(4.0);
        }

        let target_vbus = self.usb.slave_vbus_present();
        let target_blocked = !self.usb.can_select_target();

        for (mode, hint) in [
            (
                UsbSwitchMode::Controller,
                "This computer owns the shared USB port",
            ),
            (
                UsbSwitchMode::Controlled,
                "The controlled computer owns the shared USB port",
            ),
            (
                UsbSwitchMode::Disconnected,
                "The shared USB port is detached from both sides",
            ),
        ] {
            let option_blocked = mode == UsbSwitchMode::Controlled && target_blocked;
            ui.horizontal(|ui| {
                let mut response = ui
                    .add_enabled_ui(!option_blocked, |ui| {
                        ui.selectable_label(*selected == Some(mode), self.t(mode.label()))
                    })
                    .inner;
                if option_blocked {
                    response = response.on_disabled_hover_text(
                        self.t("Target not detected (USB2 disconnected or powered off)"),
                    );
                }
                if response.clicked() {
                    *selected = Some(mode);
                }
                if mode == UsbSwitchMode::Controlled {
                    if let Some(vbus_on) = target_vbus {
                        let (badge, tone, tip) = if vbus_on {
                            (
                                self.t("Target online"),
                                Tone::Success,
                                self.t("Target USB detected"),
                            )
                        } else {
                            (
                                self.t("Target offline"),
                                Tone::Warning,
                                self.t("Target not detected (USB2 disconnected or powered off)"),
                            )
                        };
                        widgets::compact_status_pill(ui, &palette, badge, tone).on_hover_text(tip);
                    }
                }
            });
            ui.label(
                RichText::new(self.t(hint))
                    .color(palette.text_dim)
                    .size(11.0),
            );
            ui.add_space(4.0);
        }

        if selected.is_none() {
            let hint = if self.usb_query_pending {
                self.t("Reading the current mode…")
            } else {
                self.t("Select a mode")
            };
            ui.label(RichText::new(hint).color(palette.text_dim).size(11.0));
        }

        ui.add_space(6.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Cancel")).clicked() {
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.usb.busy {
                    ui.spinner();
                }
                let blocked_selection =
                    *selected == Some(UsbSwitchMode::Controlled) && target_blocked;
                let can_apply = selected.is_some()
                    && !blocked_selection
                    && !self.usb.busy
                    && !self.usb.in_cooldown();
                ui.add_enabled_ui(can_apply, |ui| {
                    if widgets::primary_button(ui, &self.theme, self.t("Apply")).clicked() {
                        if let Some(mode) = *selected {
                            self.apply_usb_mode(mode);
                            *close = true;
                        }
                    }
                });
            });
        });
    }

    fn led_body(&mut self, ui: &mut Ui, close: &mut bool) {
        let palette = self.theme.palette;
        let state = self.led.unwrap_or_default();
        ui.label(
            RichText::new(self.t(
                "Reported by the firmware, not by this computer; refreshed while this window is \
                 open.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(10.0);
        for (label, on) in [
            (self.t("Num Lock"), state.num_lock()),
            (self.t("Caps Lock"), state.caps_lock()),
            (self.t("Scroll Lock"), state.scroll_lock()),
        ] {
            ui.horizontal(|ui| {
                let color = if on {
                    palette.success
                } else {
                    palette.text_dim
                };
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, color);
                ui.label(RichText::new(label).color(palette.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(if on { self.t("ON") } else { self.t("off") })
                            .font(egui::FontId::monospace(11.0))
                            .color(color),
                    );
                });
            });
        }
        ui.add_space(10.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::primary_button(ui, &self.theme, self.t("Close")).clicked() {
                *close = true;
            }
        });
    }

    fn import_report_body(&mut self, ui: &mut Ui, state: &mut ImportReportState, close: &mut bool) {
        let palette = self.theme.palette;
        ui.label(
            RichText::new(self.t(
                "The imported values are already applied and written to the new JSON \
                 configuration.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(10.0);
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                for note in &state.report.notes {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("✓").color(palette.success));
                        ui.label(RichText::new(note).color(palette.text).size(12.0));
                    });
                }
                for warning in &state.report.warnings {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("!").color(palette.warning));
                        ui.label(RichText::new(warning).color(palette.warning).size(12.0));
                    });
                }
            });
        ui.add_space(10.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Open settings")).clicked() {
                self.dialog = Dialog::Settings(Box::new(SettingsState::new(&self.config)));
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::primary_button(ui, &self.theme, self.t("Done")).clicked() {
                    *close = true;
                }
            });
        });
    }

    fn confirm_mcu_body(&mut self, ui: &mut Ui, close: &mut bool) {
        let palette = self.theme.palette;
        ui.label(
            RichText::new(self.t(
                "The MCU restarts and the control interface disappears for a moment. Remote \
                 control stops and every held key is released.",
            ))
            .color(palette.text_muted)
            .size(12.0),
        );
        ui.add_space(12.0);
        widgets::hairline(ui, &palette);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, &self.theme, self.t("Cancel")).clicked() {
                *close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::danger_button(ui, &self.theme, self.t("Reboot MCU")).clicked() {
                    self.reboot_mcu();
                    *close = true;
                }
            });
        });
    }

    fn notify(&mut self, tone: Tone, text: impl Into<String>) {
        let text = text.into();
        crate::app::KvmApp::push_notice(self, tone, text);
    }
}

fn mode_label(video: &VideoPrefs, l: Lang) -> String {
    if video.width == 0 || video.height == 0 {
        l.t("Highest available").to_string()
    } else {
        format!("{}x{} @ {}fps", video.width, video.height, video.fps)
    }
}

/// Accumulate presses so a modifier plus keys combine, unlike a replacing snapshot.
fn capture_chord_keys(ui: &mut Ui, chord: &mut Chord) {
    let events = ui.input(|input| input.events.clone());
    let modifiers = ui.input(|input| input.modifiers);
    for event in &events {
        if let egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            ..
        } = event
        {
            let Some(physical) = physical_key
                .and_then(input::physical_key)
                .or_else(|| input::physical_key(*key))
            else {
                continue;
            };
            let usage = physical.hid_usage();
            if let Some(bit) = physical.modifier_bit() {
                chord.modifiers |= bit;
            } else {
                // The snapshot covers a modifier that was already held when recording started.
                chord.modifiers |= modifier_mask(&modifiers);
                if usage != 0 && !chord.keys.contains(&usage) && chord.keys.len() < MAX_CHORD_KEYS {
                    chord.keys.push(usage);
                }
            }
            chord.canonicalise();
        }
    }
}

/// Windows executes `Win+L`, `Alt+Tab` and `Ctrl+Alt+Del` itself, so those need the pad.
const SCREEN_MODIFIERS: [(&str, u8); 4] = [
    ("Ctrl", modifier::LEFT_CTRL),
    ("Shift", modifier::LEFT_SHIFT),
    ("Alt", modifier::LEFT_ALT),
    ("Meta", modifier::LEFT_GUI),
];

const SCREEN_KEYS: [(&str, PhysicalKey); 19] = [
    ("Tab", PhysicalKey::Tab),
    ("Esc", PhysicalKey::Escape),
    ("Del", PhysicalKey::Delete),
    ("PrtSc", PhysicalKey::PrintScreen),
    ("Caps", PhysicalKey::CapsLock),
    ("Num", PhysicalKey::NumLock),
    ("Menu", PhysicalKey::ContextMenu),
    ("F1", PhysicalKey::F1),
    ("F2", PhysicalKey::F2),
    ("F3", PhysicalKey::F3),
    ("F4", PhysicalKey::F4),
    ("F5", PhysicalKey::F5),
    ("F6", PhysicalKey::F6),
    ("F7", PhysicalKey::F7),
    ("F8", PhysicalKey::F8),
    ("F9", PhysicalKey::F9),
    ("F10", PhysicalKey::F10),
    ("F11", PhysicalKey::F11),
    ("F12", PhysicalKey::F12),
];

fn screen_key_pad(ui: &mut Ui, theme: &Theme, chord: &mut Chord, l: Lang) {
    let palette = theme.palette;
    ui.add_space(8.0);
    ui.label(
        RichText::new(l.t(
            "Click a key the host would intercept. The physical key for these combinations is \
             taken by Windows before this window sees it.",
        ))
        .font(FontId::proportional(10.5))
        .color(palette.text_dim),
    );
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for (label, bit) in SCREEN_MODIFIERS {
            if key_toggle(ui, &palette, label, chord.modifiers & bit != 0).clicked() {
                toggle_modifier(chord, bit);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (label, key) in SCREEN_KEYS {
            let usage = key.hid_usage();
            if key_toggle(ui, &palette, label, chord.keys.contains(&usage)).clicked() {
                toggle_usage(chord, usage);
            }
        }
    });
}

fn toggle_modifier(chord: &mut Chord, bit: u8) {
    if chord.modifiers & bit != 0 {
        chord.modifiers &= !bit;
    } else {
        chord.modifiers |= bit;
    }
    chord.canonicalise();
}

fn toggle_usage(chord: &mut Chord, usage: u8) {
    if let Some(position) = chord.keys.iter().position(|key| *key == usage) {
        chord.keys.remove(position);
    } else if usage != 0 && chord.keys.len() < MAX_CHORD_KEYS {
        chord.keys.push(usage);
    }
    chord.canonicalise();
}

fn key_toggle(ui: &mut Ui, palette: &Palette, label: &str, active: bool) -> egui::Response {
    let button = egui::Button::new(RichText::new(label).font(FontId::proportional(11.0)).color(
        if active {
            palette.accent
        } else {
            palette.text_muted
        },
    ))
    .fill(if active {
        palette.accent_soft
    } else {
        palette.canvas
    })
    .stroke(Stroke::new(
        1.0,
        if active {
            palette.accent
        } else {
            palette.border_soft
        },
    ))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(48.0, 24.0));
    ui.add(button)
}

fn small_button(ui: &mut Ui, theme: &Theme, label: &str) -> egui::Response {
    let palette = theme.palette;
    ui.add(
        egui::Button::new(RichText::new(label).color(palette.text).small())
            .fill(palette.canvas)
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Test-only: typing plan for the text dialog content.
pub fn text_plan(text: &str) -> Result<SendPlan, kvm_core::TextPlanError> {
    SendPlan::typing(text)
}

/// Test-only: empty player used to drive dialog state machines.
pub fn empty_player(plan: SendPlan) -> PlanPlayer {
    PlanPlayer::new(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_none_blocks_nothing() {
        assert!(!Dialog::None.is_open());
        assert!(!Dialog::None.blocks_input());
        assert!(Dialog::Leds.blocks_input());
        assert!(Dialog::UsbSwitch {
            selected: Some(UsbSwitchMode::Controller)
        }
        .is_open());
    }

    #[test]
    fn the_usb_selection_lives_in_the_dialog_state() {
        // A local inside the body would reset each frame, so Apply would resend the old mode.
        let mut dialog = Dialog::UsbSwitch {
            selected: Some(UsbSwitchMode::Controller),
        };
        if let Dialog::UsbSwitch { selected } = &mut dialog {
            *selected = Some(UsbSwitchMode::Controlled);
        }
        match &dialog {
            Dialog::UsbSwitch { selected } => {
                assert_eq!(*selected, Some(UsbSwitchMode::Controlled));
            }
            other => panic!("unexpected dialog {other:?}"),
        }
    }

    #[test]
    fn text_state_reports_unsupported_characters() {
        let mut state = TextInputState::default();
        state.set_text("héllo".to_string());
        assert_eq!(state.unsupported.len(), 1);
        assert!(!state.is_sendable());
        state.set_text("hello".to_string());
        assert!(state.unsupported.is_empty());
        assert!(state.is_sendable());
        // Whitespace-only text is legitimate: a remote BIOS or login prompt may need exactly that.
        for text in [" ", "\t", "\n", "  \r\n"] {
            state.set_text(text.to_string());
            assert!(state.is_sendable(), "{text:?} should be sendable");
        }
        state.set_text(String::new());
        assert!(!state.is_sendable(), "empty text must not be sendable");
    }

    #[test]
    fn the_text_plan_follows_the_selected_pace() {
        let mut state = TextInputState::default();
        state.set_text("ab".to_string());
        let fast = state.plan(false).expect("plan");
        state.slow = true;
        let slow = state.plan(false).expect("plan");
        assert!(slow.duration() > fast.duration());
        assert_eq!(slow.total_steps(), fast.total_steps());
    }

    #[test]
    fn the_text_plan_auto_compensates_target_caps_lock_by_default() {
        let mut state = TextInputState::default();
        assert!(state.compensate_caps_lock);
        state.set_text("aA1".to_string());

        let compensated = state.plan(true).expect("plan");
        // 'a' -> Shift+A, 'A' -> plain A, '1' -> plain 1
        assert_eq!(
            compensated.actions()[0].payload.byte(2),
            modifier::LEFT_SHIFT
        );
        assert_eq!(compensated.actions()[2].payload.byte(2), 0);
        assert_eq!(compensated.actions()[4].payload.byte(2), 0);

        // Disabling compensation sends unadjusted Shift bits.
        state.compensate_caps_lock = false;
        let raw = state.plan(true).expect("plan");
        assert_eq!(raw.actions()[0].payload.byte(2), 0);
        assert_eq!(raw.actions()[2].payload.byte(2), modifier::LEFT_SHIFT);
    }

    #[test]
    fn the_key_pad_toggles_modifiers_and_keys() {
        let mut chord = Chord::default();
        toggle_modifier(&mut chord, modifier::LEFT_GUI);
        assert_eq!(chord.modifiers, modifier::LEFT_GUI);
        toggle_usage(&mut chord, PhysicalKey::L.hid_usage());
        assert_eq!(chord.label(), "Meta+L");
        toggle_usage(&mut chord, PhysicalKey::L.hid_usage());
        assert_eq!(chord.label(), "Meta");
        toggle_modifier(&mut chord, modifier::LEFT_GUI);
        assert!(chord.is_empty());

        for key in [
            PhysicalKey::A,
            PhysicalKey::B,
            PhysicalKey::C,
            PhysicalKey::D,
            PhysicalKey::E,
            PhysicalKey::F,
        ] {
            toggle_usage(&mut chord, key.hid_usage());
        }
        toggle_usage(&mut chord, PhysicalKey::G.hid_usage());
        assert_eq!(chord.keys.len(), MAX_CHORD_KEYS);
    }

    #[test]
    fn a_recording_dialog_owns_escape() {
        let mut settings = SettingsState::new(&Config::default());
        settings.capturing = Some(0);
        let mut dialog = Dialog::Settings(Box::new(settings));
        assert!(dialog.captures_keys());
        dialog.cancel_capture();
        assert!(!dialog.captures_keys());
        match &dialog {
            Dialog::Settings(state) => assert!(state.capturing.is_none()),
            other => panic!("unexpected dialog {other:?}"),
        }

        let mut chord = Dialog::CustomChord(Box::new(ChordState {
            chord: Chord::new(modifier::LEFT_GUI, [PhysicalKey::L.hid_usage()]),
        }));
        assert!(chord.captures_keys());
        chord.cancel_capture();
        match &chord {
            Dialog::CustomChord(state) => assert!(state.chord.is_empty()),
            other => panic!("unexpected dialog {other:?}"),
        }
        // Everything else keeps Escape as "close".
        assert!(!Dialog::Leds.captures_keys());
    }

    #[test]
    fn caps_lock_on_the_target_shows_compensation_or_warning_notice() {
        assert!(caps_lock_notice(None, true, Lang::ENGLISH).is_none());
        let off = kvm_core::protocol::LedState::from_raw(0);
        assert!(caps_lock_notice(Some(off), true, Lang::ENGLISH).is_none());
        let caps = kvm_core::protocol::LedState::from_raw(0b010);
        assert_eq!(
            caps_lock_notice(Some(caps), true, Lang::ENGLISH).map(|(tone, _)| tone),
            Some(Tone::Accent)
        );
        assert_eq!(
            caps_lock_notice(Some(caps), false, Lang::ENGLISH).map(|(tone, _)| tone),
            Some(Tone::Warning)
        );
        assert!(caps_lock_notice(Some(caps), true, Lang::CHINESE).is_some());
        assert!(caps_lock_notice(Some(caps), false, Lang::CHINESE).is_some());
    }

    #[test]
    fn settings_copy_does_not_alias_the_live_config() {
        let mut config = Config::default();
        config.video.width = 1280;
        let mut state = SettingsState::new(&config);
        state.draft.video.width = 640;
        assert_eq!(config.video.width, 1280);
        assert_eq!(state.draft.video.width, 640);
    }

    #[test]
    fn text_plan_helper_rejects_unsupported_text() {
        assert!(text_plan("ok").is_ok());
        assert!(text_plan("✗").is_err());
    }
}
