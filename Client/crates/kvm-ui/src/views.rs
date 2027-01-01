//! Layout: toolbar, control panel, video viewport and status bar.

use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, Vec2,
};
use kvm_core::config::{MouseModePref, RecordingFormatPref, ScreenshotAction};
use kvm_core::geometry;
use kvm_core::UsbSwitchMode;

use crate::app::KvmApp;
use crate::commands::{PlatformCommand, SystemTool};
use crate::dialogs::{ChordState, Dialog};
use crate::state::{ControlPhase, PauseReason, RecordingState, Tone};
use crate::theme::Theme;
use crate::widgets::{self, Icon};

impl KvmApp {
    pub(crate) fn draw_toolbar(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let theme = self.theme;
        egui::Panel::top("kvm-toolbar")
            .exact_size(60.0)
            .frame(egui::Frame::NONE.fill(palette.panel))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.border_soft),
                );
                ui.horizontal_centered(|ui| {
                    ui.add_space(16.0);
                    self.draw_logo(ui);
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("KVM Card")
                                .font(FontId::new(15.0, Theme::display_family()))
                                .color(palette.text),
                        );
                        ui.label(
                            RichText::new(self.t("USB KVM control"))
                                .font(FontId::proportional(10.5))
                                .color(palette.text_dim),
                        );
                    });
                    ui.add_space(16.0);
                    vertical_divider(ui, &palette);
                    ui.add_space(12.0);

                    self.video_menu(ui);
                    ui.add_space(6.0);
                    self.controls_menu(ui);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        if widgets::icon_button(
                            ui,
                            &theme,
                            if self.fullscreen {
                                Icon::ExitFullscreen
                            } else {
                                Icon::Fullscreen
                            },
                            self.t("Full screen (F11)"),
                            self.fullscreen,
                        )
                        .clicked()
                        {
                            let ctx = ui.ctx().clone();
                            self.toggle_fullscreen(&ctx);
                        }
                        // Shows the language a click would switch to.
                        let language_label = match self.config.interface.language {
                            kvm_core::config::LanguagePref::Chinese => "EN",
                            kvm_core::config::LanguagePref::English => "中",
                        };
                        let language_button = ui
                            .add(
                                egui::Button::new(
                                    RichText::new(language_label)
                                        .font(FontId::proportional(11.5))
                                        .strong()
                                        .color(palette.text),
                                )
                                .fill(palette.surface)
                                .stroke(Stroke::new(1.0, palette.border_soft))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::splat(32.0)),
                            )
                            .on_hover_text(self.t("Switch language"));
                        if language_button.clicked() {
                            self.toggle_language();
                        }
                        if widgets::icon_button(
                            ui,
                            &theme,
                            Icon::Settings,
                            self.t("Settings"),
                            false,
                        )
                        .clicked()
                        {
                            self.open_settings();
                        }
                        if widgets::icon_button(
                            ui,
                            &theme,
                            Icon::PanelRight,
                            self.t("Show or hide the control panel"),
                            self.config.interface.show_panel,
                        )
                        .clicked()
                        {
                            self.config.interface.show_panel = !self.config.interface.show_panel;
                            self.save_config();
                        }
                        let camera_enabled = self.texture.is_some() && !self.screenshot_pending;
                        let screenshot_tip = format!(
                            "{}\n{}",
                            match self.config.capture.screenshot_action {
                                ScreenshotAction::QuickSave => {
                                    self.t("Quick screenshot (auto-save without dialog)")
                                }
                                ScreenshotAction::CopyToClipboard => {
                                    self.t("Copy screenshot to clipboard")
                                }
                                ScreenshotAction::SaveAs => {
                                    self.t("Save screenshot as…")
                                }
                            },
                            self.t("Right-click for more screenshot options")
                        );
                        let camera_response = ui
                            .add_enabled_ui(camera_enabled, |ui| {
                                widgets::icon_button(
                                    ui,
                                    &theme,
                                    Icon::Camera,
                                    &screenshot_tip,
                                    false,
                                )
                            })
                            .inner;
                        if camera_response.clicked() {
                            self.request_screenshot();
                        }
                        let default_action = self.config.capture.screenshot_action;
                        let has_capture_dir = self.capabilities.capture_directory;
                        camera_response.context_menu(|ui| {
                            ui.set_min_width(224.0);
                            if ui
                                .add_enabled(
                                    camera_enabled,
                                    egui::Button::new(self.t("Quick save (no dialog)")),
                                )
                                .clicked()
                            {
                                self.request_screenshot_with(ScreenshotAction::QuickSave);
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    camera_enabled,
                                    egui::Button::new(self.t("Copy screenshot to clipboard")),
                                )
                                .clicked()
                            {
                                self.request_screenshot_with(ScreenshotAction::CopyToClipboard);
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    camera_enabled,
                                    egui::Button::new(self.t("Save screenshot as…")),
                                )
                                .clicked()
                            {
                                self.request_screenshot_with(ScreenshotAction::SaveAs);
                                ui.close();
                            }
                            ui.separator();
                            ui.label(
                                RichText::new(self.t("Default click action"))
                                    .color(palette.text_dim)
                                    .size(11.0),
                            );
                            for action in ScreenshotAction::ALL {
                                if ui
                                    .selectable_label(
                                        default_action == action,
                                        self.t(action.label()),
                                    )
                                    .clicked()
                                {
                                    self.set_screenshot_action(action);
                                    ui.close();
                                }
                            }
                            if has_capture_dir {
                                ui.separator();
                                if ui.button(self.t("Choose save folder…")).clicked() {
                                    self.pick_capture_directory();
                                    ui.close();
                                }
                                if ui.button(self.t("Open save folder")).clicked() {
                                    self.open_capture_directory();
                                    ui.close();
                                }
                            }
                        });

                        ui.add_enabled_ui(camera_enabled, |ui| {
                            if widgets::icon_button(
                                ui,
                                &theme,
                                Icon::Copy,
                                self.t("Copy screenshot to clipboard"),
                                false,
                            )
                            .clicked()
                            {
                                self.request_screenshot_with(ScreenshotAction::CopyToClipboard);
                            }
                        });

                        if self.capabilities.video_recording {
                            let is_recording = self.recording.active;
                            let record_enabled = is_recording
                                || (self.video_state.is_ready()
                                    && self.texture.is_some()
                                    && !self.recording.pending);
                            let timer_text = is_recording.then(|| {
                                RecordingState::format_duration(
                                    self.recording.elapsed_secs(self.now),
                                )
                            });
                            let record_tip = if is_recording {
                                let fmt = self.recording.format.as_deref().unwrap_or("Video");
                                format!(
                                    "{}\n{}",
                                    self.lang()
                                        .recording_active_tip(fmt, self.recording.with_audio),
                                    self.t("Click to stop and save recording")
                                )
                            } else {
                                format!(
                                    "{}\n{}",
                                    self.t("Record audio and video"),
                                    self.t("Right-click for recording options")
                                )
                            };
                            let record_response = ui
                                .add_enabled_ui(record_enabled, |ui| {
                                    widgets::recording_button(
                                        ui,
                                        &theme,
                                        is_recording,
                                        timer_text.as_deref(),
                                        &record_tip,
                                    )
                                })
                                .inner;
                            if record_response.clicked() {
                                self.toggle_recording();
                            }
                            let mut record_audio = self.config.capture.record_audio;
                            let selected_format = self.config.capture.recording_format;
                            let can_pick_format = self.capabilities.recording_format_selection;
                            record_response.context_menu(|ui| {
                                ui.set_min_width(220.0);
                                if ui
                                    .add_enabled(
                                        !is_recording,
                                        egui::Checkbox::new(
                                            &mut record_audio,
                                            self.t("Include capture audio"),
                                        ),
                                    )
                                    .changed()
                                {
                                    self.set_record_audio(record_audio);
                                }
                                if can_pick_format {
                                    ui.separator();
                                    ui.label(
                                        RichText::new(self.t("Recording format"))
                                            .color(palette.text_dim)
                                            .size(11.0),
                                    );
                                    for fmt in RecordingFormatPref::ALL {
                                        if ui
                                            .add_enabled(
                                                !is_recording,
                                                egui::Button::selectable(
                                                    selected_format == fmt,
                                                    self.t(fmt.label()),
                                                ),
                                            )
                                            .clicked()
                                        {
                                            self.set_recording_format(fmt);
                                            ui.close();
                                        }
                                    }
                                }
                                if has_capture_dir {
                                    ui.separator();
                                    if ui.button(self.t("Choose save folder…")).clicked() {
                                        self.pick_capture_directory();
                                        ui.close();
                                    }
                                    if ui.button(self.t("Open save folder")).clicked() {
                                        self.open_capture_directory();
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if self.capabilities.audio_monitoring {
                            let audio_active = self.audio_state.active;
                            let tip = if audio_active {
                                let device = self
                                    .audio_state
                                    .device
                                    .as_deref()
                                    .unwrap_or(self.t("Audio"));
                                format!(
                                    "{}\n{}",
                                    self.lang().audio_monitoring_active(device),
                                    self.t("Right-click to choose an audio device")
                                )
                            } else {
                                format!(
                                    "{}\n{}",
                                    self.t("Monitor capture audio"),
                                    self.t("Right-click to choose an audio device")
                                )
                            };
                            let response = widgets::icon_button(
                                ui,
                                &theme,
                                if audio_active {
                                    Icon::VolumeOn
                                } else {
                                    Icon::VolumeOff
                                },
                                &tip,
                                audio_active,
                            );
                            if response.clicked() {
                                self.toggle_audio_monitor();
                            }
                            let audio_devices = self.audio_devices.clone();
                            let selected_audio = self.config.audio.device_name.clone();
                            response.context_menu(|ui| {
                                ui.set_min_width(220.0);
                                if ui
                                    .selectable_label(
                                        selected_audio.is_none(),
                                        self.t("Auto (match capture card)"),
                                    )
                                    .clicked()
                                {
                                    self.select_audio_device(None);
                                    ui.close();
                                }
                                for device in &audio_devices {
                                    let is_selected =
                                        selected_audio.as_deref() == Some(device.name.as_str());
                                    if ui.selectable_label(is_selected, &device.name).clicked() {
                                        self.select_audio_device(Some(device.name.clone()));
                                        ui.close();
                                    }
                                }
                                if audio_devices.is_empty() {
                                    ui.label(
                                        RichText::new(self.t("No audio input device found"))
                                            .color(palette.text_dim)
                                            .size(11.5),
                                    );
                                }
                                ui.separator();
                                if ui.button(self.t("Refresh audio devices")).clicked() {
                                    self.refresh_audio_devices();
                                    ui.close();
                                }
                            });
                        }
                    });
                });
            });
    }

    fn draw_logo(&self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(9), palette.accent);
        widgets::paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
            Icon::Monitor,
            Color32::WHITE,
        );
    }

    fn video_menu(&mut self, ui: &mut egui::Ui) {
        let connected = self.video_state.is_ready() || self.video_state.is_busy();
        let label = self
            .active_device_name()
            .map(|name| truncate(name, 26))
            .unwrap_or_else(|| self.t("No video device").to_string());
        let trigger = menu_trigger(ui, &self.theme, Some(Icon::Monitor), &label, connected);
        egui::Popup::menu(&trigger).show(|ui| self.video_menu_content(ui));
    }

    fn video_menu_content(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        {
            ui.set_min_width(260.0);
            ui.label(
                RichText::new(self.t("CAPTURE DEVICE"))
                    .font(FontId::proportional(10.0))
                    .color(palette.text_dim),
            );
            if self.video_devices.is_empty() {
                ui.label(
                    RichText::new(self.t("No capture device found"))
                        .color(palette.text_dim)
                        .size(12.0),
                );
            }
            let devices = self.video_devices.clone();
            for device in devices {
                let selected = self.is_selected_device(&device);
                let label = self.device_label(&device);
                if ui
                    .selectable_label(selected, RichText::new(label).size(12.5))
                    .clicked()
                {
                    self.connect_video(device);
                    ui.close();
                }
            }
            ui.add_space(4.0);
            ui.separator();
            if ui.button(self.t("Refresh device list")).clicked() {
                self.refresh_devices();
                ui.close();
            }
            if ui
                .add_enabled(
                    self.video_state.is_ready(),
                    egui::Button::new(self.t("Disconnect video")),
                )
                .clicked()
            {
                self.disconnect_video();
                ui.close();
            }
            if self.capabilities.window_resize
                && ui
                    .add_enabled(
                        self.video_info.is_some(),
                        egui::Button::new(self.t("Resize window to the video (1:1)")),
                    )
                    .clicked()
            {
                self.fit_window_to_video(ui.ctx());
                ui.close();
            }
        }
    }

    fn controls_menu(&mut self, ui: &mut egui::Ui) {
        let trigger = menu_trigger(
            ui,
            &self.theme,
            Some(Icon::Keyboard),
            self.t("Controls"),
            false,
        );
        egui::Popup::menu(&trigger).show(|ui| {
            ui.set_min_width(232.0);
            let hid_ready = self.hid_state.is_ready();
            let controlling = self.control != ControlPhase::Off;
            if ui
                .add_enabled(
                    hid_ready && !controlling,
                    egui::Button::new(self.t("Start remote control")),
                )
                .clicked()
            {
                self.start_control();
                ui.close();
            }
            if ui
                .add_enabled(
                    controlling,
                    egui::Button::new(self.t("Stop remote control")),
                )
                .clicked()
            {
                self.stop_control();
                ui.close();
            }
            ui.separator();
            if ui.button(self.t("Custom chord…")).clicked() {
                self.dialog = Dialog::CustomChord(Box::<ChordState>::default());
                ui.close();
            }
            if ui.button(self.t("Send text…")).clicked() {
                self.open_text_input();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(hid_ready, egui::Button::new(self.t("Keyboard LEDs…")))
                .clicked()
            {
                self.open_led_dialog();
                ui.close();
            }
            if ui
                .add_enabled(hid_ready, egui::Button::new(self.t("USB data switch…")))
                .clicked()
            {
                self.open_usb_switch();
                ui.close();
            }
            ui.separator();
            let hid_label = if self.capabilities.hid_user_gesture && !hid_ready {
                self.t("Select & connect KVM device")
            } else {
                self.t("Reload keyboard / mouse")
            };
            if ui.button(hid_label).clicked() {
                self.reconnect_hid();
                ui.close();
            }
            if ui
                .add_enabled(hid_ready, egui::Button::new(self.t("Release all keys")))
                .clicked()
            {
                self.release_all_keys();
                ui.close();
            }
            ui.separator();
            if ui.button(self.t("Reboot MCU…")).clicked() {
                self.dialog = Dialog::ConfirmMcuReset;
                ui.close();
            }
            if self.capabilities.local_tools {
                ui.menu_button(self.t("Local tools"), |ui| {
                    for tool in SystemTool::ALL {
                        if ui.button(self.t(tool.label())).clicked() {
                            self.backend_send(PlatformCommand::OpenSystemTool(tool));
                            ui.close();
                        }
                    }
                });
            }
        });
    }

    pub(crate) fn release_all_keys(&mut self) {
        self.row_release_all();
        self.notify_ok(self.t("All keys released"));
    }

    pub(crate) fn draw_panel(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let width = self.config.interface.panel_width.clamp(
            kvm_core::config::PANEL_WIDTH_MIN,
            kvm_core::config::PANEL_WIDTH_MAX,
        );
        // Explicit width: content must not grow the panel; drag its edge to resize.
        let panel = egui::Panel::right("kvm-panel")
            .frame(egui::Frame::NONE.fill(palette.panel).inner_margin(Margin {
                left: 14,
                right: 14,
                top: 14,
                bottom: 12,
            }))
            .size_range(kvm_core::config::PANEL_WIDTH_MIN..=kvm_core::config::PANEL_WIDTH_MAX)
            .exact_size(width);
        let response = panel.show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().vline(
                rect.left() - 14.0,
                rect.y_range(),
                Stroke::new(1.0, palette.border_soft),
            );
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.control_card(ui);
                    ui.add_space(10.0);
                    self.presets_card(ui);
                    ui.add_space(10.0);
                    self.leds_card(ui);
                    ui.add_space(10.0);
                    self.usb_card(ui);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("KVM Card {}", env!("CARGO_PKG_VERSION")))
                            .font(FontId::proportional(10.5))
                            .color(palette.text_dim),
                    );
                });
        });
        let edge = response.response.rect.left();
        let pointer = ui.ctx().input(|input| input.pointer.interact_pos());
        let screen = ui.max_rect();
        if let Some(position) = pointer {
            if (position.x - edge).abs() <= 8.0 {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                if ui.ctx().input(|input| input.pointer.primary_down()) {
                    self.config.interface.panel_width = (screen.right() - position.x).clamp(
                        kvm_core::config::PANEL_WIDTH_MIN,
                        kvm_core::config::PANEL_WIDTH_MAX,
                    );
                }
            }
        }
    }

    fn control_card(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let theme = self.theme;
        crate::theme::card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (tone, headline) = match self.control {
                ControlPhase::Live => (Tone::Success, self.t("Controlling").to_string()),
                ControlPhase::Off => (Tone::Neutral, self.t("Not controlling").to_string()),
                ControlPhase::Paused(reason) => {
                    (Tone::Warning, self.lang().paused(reason.label(self.lang())))
                }
            };
            ui.horizontal(|ui| {
                let color = palette.state_color(tone);
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.5, color);
                ui.label(
                    RichText::new(headline)
                        .font(FontId::new(14.0, Theme::display_family()))
                        .color(palette.text),
                );
            });
            ui.add_space(2.0);
            let hint = if self.control.is_live() {
                if self.relative_pointer() {
                    self.config
                        .control
                        .release_key
                        .physical_key()
                        .map(|key| self.lang().relative_locked_release(self.t(key.label())))
                        .unwrap_or_else(|| self.t("Relative pointer, cursor locked").to_string())
                } else {
                    self.config
                        .control
                        .release_key
                        .physical_key()
                        .map(|key| self.lang().press_key_to_release(self.t(key.label())))
                        .unwrap_or_else(|| self.t("Use the stop button to release").to_string())
                }
            } else {
                match self.control {
                    ControlPhase::Live => self.t("Controlling").to_string(),
                    ControlPhase::Off => self
                        .t("Start control to forward keyboard and mouse")
                        .to_string(),
                    ControlPhase::Paused(PauseReason::Task) => {
                        self.t("An input task owns the keyboard").to_string()
                    }
                    ControlPhase::Paused(PauseReason::LocalInput) => {
                        self.t("A dialog is taking local input").to_string()
                    }
                    ControlPhase::Paused(PauseReason::FocusLost) => {
                        self.t("Bring this window to the front").to_string()
                    }
                    ControlPhase::Paused(PauseReason::NoVideo) => {
                        self.t("Connect a video device first").to_string()
                    }
                    ControlPhase::Paused(PauseReason::DeviceError) => {
                        self.t("Keyboard/mouse device is not ready").to_string()
                    }
                }
            };
            ui.label(
                RichText::new(hint)
                    .font(FontId::proportional(11.5))
                    .color(palette.text_muted),
            );
            if self.control.is_live()
                && self.capabilities.keyboard_lock_in_fullscreen
                && !self.fullscreen
            {
                ui.label(
                    RichText::new(self.t("Enter full screen to lock system shortcuts"))
                        .font(FontId::proportional(10.5))
                        .color(palette.text_dim),
                );
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("Mouse")).color(palette.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("panel-mouse-mode")
                        .selected_text(self.t(self.config.control.mouse_mode.label()))
                        .width(112.0)
                        .show_ui(ui, |ui| {
                            for pref in MouseModePref::ALL {
                                let response = ui
                                    .selectable_label(
                                        self.config.control.mouse_mode == pref,
                                        self.t(pref.label()),
                                    )
                                    .on_hover_text(match pref {
                                        MouseModePref::Auto => {
                                            self.t("Absolute on the desktop, relative in BIOS/UEFI")
                                        }
                                        MouseModePref::Absolute => {
                                            self.t("Report-protocol absolute pointer")
                                        }
                                        MouseModePref::Relative => self
                                            .t("Boot/Report relative pointer with a locked cursor"),
                                    });
                                if response.clicked() {
                                    self.set_mouse_mode_pref(pref);
                                }
                            }
                        });
                });
            });
            let detail = if self.mouse_topology_busy {
                self.t("switching the controlled USB topology…").to_string()
            } else if self.mouse_config_unsupported {
                self.t("absolute only · this firmware has no relative mode")
                    .to_string()
            } else if let Some(status) = self.mouse_status {
                self.lang().mouse_detail(
                    self.t(self.effective_mouse_mode().label()),
                    self.t(status.mouse_protocol.label()),
                    if status.configured {
                        self.t("target USB ready")
                    } else {
                        self.t("target USB not configured")
                    },
                )
            } else {
                self.lang()
                    .mouse_detail_unknown(self.t(self.effective_mouse_mode().label()))
            };
            ui.label(
                RichText::new(detail)
                    .font(FontId::proportional(10.5))
                    .color(palette.text_dim),
            );

            if self.task.shows_progress() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(&self.task.label)
                        .font(FontId::proportional(11.0))
                        .color(palette.text_muted),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new(self.task.progress())
                        .show_percentage()
                        .desired_width(ui.available_width()),
                );
                ui.add_space(6.0);
                if widgets::secondary_button(ui, &theme, self.t("Cancel task")).clicked() {
                    self.cancel_task();
                }
                return;
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let can_start = self.hid_state.is_ready()
                    && (self.video_state.is_ready() || self.relative_pointer())
                    && !self.control.is_live();
                let start = action_button(ui, &theme, self.t("Start control"), can_start, true);
                if start.clicked() {
                    self.start_control();
                }
                let stop = action_button(
                    ui,
                    &theme,
                    self.t("Stop"),
                    self.control != ControlPhase::Off,
                    false,
                );
                if stop.clicked() {
                    self.stop_control();
                }
            });
            // A dead HID link needed the menu to reload; offer that action in the failing card.
            if matches!(
                self.hid_state,
                kvm_core::LinkState::Failed(_) | kvm_core::LinkState::Disconnected
            ) {
                ui.add_space(6.0);
                let label = if self.capabilities.hid_user_gesture {
                    self.t("Select & connect KVM device")
                } else {
                    self.t("Reconnect keyboard / mouse")
                };
                if widgets::secondary_button(ui, &theme, label).clicked() {
                    self.reconnect_hid();
                }
            }
        });
    }

    fn presets_card(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let theme = self.theme;
        let presets: Vec<(usize, String, String)> = self
            .config
            .usable_presets()
            .map(|(index, preset)| {
                (
                    index,
                    preset.name.clone(),
                    crate::i18n::chord_label(self.lang(), &preset.chord),
                )
            })
            .collect();
        crate::theme::card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_heading(ui, &theme, self.t("Shortcuts"), None);
            ui.add_space(6.0);
            let enabled = self.hid_state.is_ready() && !self.task.shows_progress();
            let width = (ui.available_width() - 8.0) / 2.0;
            egui::Grid::new("preset-grid")
                .num_columns(2)
                .spacing(Vec2::new(6.0, 6.0))
                .show(ui, |ui| {
                    for (column, (index, name, label)) in presets.iter().enumerate() {
                        let button =
                            egui::Button::new(RichText::new(name).font(FontId::proportional(12.0)))
                                .fill(palette.canvas)
                                .stroke(Stroke::new(1.0, palette.border_soft))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(width, 28.0));
                        let response = ui.add_enabled(enabled, button);
                        let response = response.on_hover_text(label);
                        if response.clicked() {
                            self.send_preset(*index);
                        }
                        if column % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            ui.add_space(8.0);
            let half = (ui.available_width() - 8.0) / 2.0;
            ui.horizontal(|ui| {
                let chord = egui::Button::new(RichText::new(self.t("Custom chord…")).size(12.0))
                    .fill(palette.canvas)
                    .stroke(Stroke::new(1.0, palette.border_soft))
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(half, 30.0));
                if ui.add_enabled(enabled, chord).clicked() {
                    self.dialog = Dialog::CustomChord(Box::<ChordState>::default());
                }
                let text = egui::Button::new(RichText::new(self.t("Send text…")).size(12.0))
                    .fill(palette.canvas)
                    .stroke(Stroke::new(1.0, palette.border_soft))
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(half, 30.0));
                if ui.add_enabled(enabled, text).clicked() {
                    self.open_text_input();
                }
            });
            if let Some(message) = &self.task.last_message {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(message)
                        .font(FontId::proportional(10.5))
                        .color(palette.text_dim),
                );
            }
        });
    }

    fn leds_card(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let theme = self.theme;
        crate::theme::card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_heading(ui, &theme, self.t("Keyboard LEDs"), None);
            ui.add_space(6.0);
            let state = self.led.unwrap_or_default();
            ui.horizontal(|ui| {
                for (label, on) in [
                    ("NUM", state.num_lock()),
                    ("CAPS", state.caps_lock()),
                    ("SCRL", state.scroll_lock()),
                ] {
                    widgets::keycap(ui, &palette, label, on);
                }
            });
            if self.led.is_none() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(if self.led_query_pending {
                        self.t("Reading…")
                    } else {
                        self.t("Not queried yet")
                    })
                    .font(FontId::proportional(10.5))
                    .color(palette.text_dim),
                );
            }
        });
    }

    fn usb_card(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        crate::theme::card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mode = self.usb.mode();
            let slave_vbus = self.usb.slave_vbus_present();
            let can_select_target = self.usb.can_select_target();
            let cooldown = self.usb.in_cooldown();
            let busy = self.usb.busy;
            let error = self.usb.error.clone();
            let base_enabled = self.hid_state.is_ready() && !busy && !cooldown;

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(self.t("USB data switch").to_uppercase())
                        .font(FontId::new(10.5, egui::FontFamily::Proportional))
                        .color(palette.text_dim)
                        .strong(),
                );
                if let Some(vbus_on) = slave_vbus {
                    let (label, tone, tip) = if vbus_on {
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
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::compact_status_pill(ui, &palette, label, tone).on_hover_text(tip);
                    });
                }
            });

            ui.add_space(6.0);
            let button_width = ((ui.available_width() - 16.0) / 3.0).max(52.0);
            ui.horizontal(|ui| {
                for candidate in [
                    UsbSwitchMode::Controller,
                    UsbSwitchMode::Controlled,
                    UsbSwitchMode::Disconnected,
                ] {
                    let label = match candidate {
                        UsbSwitchMode::Controller => self.t("Host"),
                        UsbSwitchMode::Controlled => self.t("Target"),
                        UsbSwitchMode::Disconnected => self.t("Off"),
                    };
                    let selected = mode == Some(candidate);
                    let target_blocked =
                        candidate == UsbSwitchMode::Controlled && !can_select_target;
                    let enabled = base_enabled && !target_blocked;
                    let button = egui::Button::new(RichText::new(label).size(11.5))
                        .fill(if selected {
                            palette.accent_soft
                        } else {
                            palette.canvas
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if selected {
                                palette.accent
                            } else {
                                palette.border_soft
                            },
                        ))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(button_width, 28.0));
                    let mut response = ui.add_enabled(enabled, button);
                    if target_blocked {
                        response = response.on_disabled_hover_text(
                            self.t("Target not detected (USB2 disconnected or powered off)"),
                        );
                    }
                    if response.clicked() {
                        self.apply_usb_mode(candidate);
                    }
                }
            });
            ui.add_space(5.0);
            let status_text = if busy {
                self.t("Switching (power reset)…").to_string()
            } else if cooldown {
                self.t("Cooling down…").to_string()
            } else if let Some(active) = mode {
                let mode_name = match active {
                    UsbSwitchMode::Controller => self.t("Host"),
                    UsbSwitchMode::Controlled => self.t("Target"),
                    UsbSwitchMode::Disconnected => self.t("Disconnected"),
                };
                self.lang().usb_path(mode_name)
            } else if self.usb_query_pending {
                self.t("Reading the current state…").to_string()
            } else {
                self.t("Not queried yet").to_string()
            };
            ui.label(
                RichText::new(status_text)
                    .font(FontId::proportional(10.5))
                    .color(palette.text_dim),
            );
            if let Some(error) = &error {
                ui.label(
                    RichText::new(error)
                        .font(FontId::proportional(10.5))
                        .color(palette.warning),
                );
            }
        });
    }

    pub(crate) fn draw_video(&mut self, root_ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(palette.canvas)
                    .inner_margin(Margin::same(12)),
            )
            .show(root_ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, Sense::hover());
                self.video_rect = rect;
                let painter = ui.painter().clone();
                painter.rect_filled(rect, CornerRadius::same(14), palette.video_backdrop);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(14),
                    Stroke::new(1.0, palette.border_soft),
                    StrokeKind::Inside,
                );

                let bezel = 10.0;
                let inner = rect.shrink(bezel);
                let source = self
                    .video_info
                    .as_ref()
                    .map(|info| (info.actual.width.max(1), info.actual.height.max(1)))
                    .unwrap_or((16, 9));
                let content = geometry::content_rect(
                    geometry::Rect::new(inner.min.x, inner.min.y, inner.width(), inner.height()),
                    source,
                    self.config.video.display,
                );
                self.content_rect = Rect::from_min_size(
                    Pos2::new(content.x, content.y),
                    Vec2::new(content.width, content.height),
                );

                // Register the surface click before the button: egui overlaps resolve last-wins.
                let surface =
                    ui.interact(inner, ui.scope_id().with("video-surface"), Sense::click());

                let state = self.video_state.clone();
                if let (Some(texture), true) = (&self.texture, self.content_rect.is_positive()) {
                    let clipped = painter.with_clip_rect(inner);
                    clipped.image(
                        texture.id(),
                        self.content_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    match &state {
                        kvm_core::LinkState::Connecting => {
                            widgets::paint_empty_state(
                                &painter,
                                inner.center(),
                                &self.theme,
                                Icon::Monitor,
                                self.t("Opening video device"),
                                self.t("The capture device is starting"),
                            );
                        }
                        kvm_core::LinkState::Failed(message) => {
                            widgets::paint_empty_state(
                                &painter,
                                inner.center(),
                                &self.theme,
                                Icon::Monitor,
                                self.t("Video device error"),
                                message,
                            );
                        }
                        _ => {
                            widgets::paint_empty_state(
                                &painter,
                                inner.center(),
                                &self.theme,
                                Icon::Monitor,
                                self.t("No video signal"),
                                self.t("Choose a capture device to begin"),
                            );
                            let button_rect = Rect::from_center_size(
                                inner.center() + Vec2::new(0.0, 66.0),
                                Vec2::new(196.0, 34.0),
                            );
                            let response = ui.put(
                                button_rect,
                                egui::Button::new(
                                    RichText::new(self.t("Choose capture device"))
                                        .font(FontId::proportional(12.5))
                                        .color(Color32::WHITE),
                                )
                                .fill(palette.accent)
                                .stroke(Stroke::new(1.0, palette.accent))
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if response.clicked() && self.video_devices.is_empty() {
                                // List empty at startup or a device appeared later; refresh as it opens.
                                self.refresh_devices();
                            }
                            egui::Popup::menu(&response).show(|ui| self.video_menu_content(ui));
                        }
                    }
                }

                let (tone, label) = match self.control {
                    ControlPhase::Live => (Tone::Success, self.t("LIVE")),
                    ControlPhase::Paused(reason) => (Tone::Warning, reason.label(self.lang())),
                    ControlPhase::Off => (Tone::Neutral, self.t("CONTROL OFF")),
                };
                let chip_color = palette.state_color(tone);
                chip(
                    &painter,
                    inner.left_top() + Vec2::new(12.0, 12.0),
                    Align2::LEFT_TOP,
                    label,
                    chip_color,
                );

                if self.recording.active {
                    let duration =
                        RecordingState::format_duration(self.recording.elapsed_secs(self.now));
                    let text = if let Some(fmt) = &self.recording.format {
                        format!("● REC {duration} · {fmt}")
                    } else {
                        format!("● REC {duration}")
                    };
                    chip(
                        &painter,
                        inner.right_top() + Vec2::new(-12.0, 12.0),
                        Align2::RIGHT_TOP,
                        &text,
                        palette.danger,
                    );
                }

                if let Some(info) = &self.video_info {
                    let text = format!(
                        "{} · {} fps · {}",
                        info.actual.resolution_label(),
                        if self.frame.fps > 0.0 {
                            self.frame.fps.round() as u32
                        } else {
                            info.actual.fps
                        },
                        info.format
                    );
                    chip(
                        &painter,
                        inner.right_bottom() - Vec2::new(12.0, 12.0),
                        Align2::RIGHT_BOTTOM,
                        &text,
                        palette.text_muted,
                    );
                }

                if !self.control.is_live() {
                    let hint = if self.control_enabled {
                        self.t("Control paused").to_string()
                    } else {
                        self.t("Click the video to start controlling").to_string()
                    };
                    chip(
                        &painter,
                        inner.center_bottom() - Vec2::new(0.0, 14.0),
                        Align2::CENTER_BOTTOM,
                        &hint,
                        palette.text_dim,
                    );
                } else if self.relative_pointer() && self.cursor_lock_needs_gesture {
                    chip(
                        &painter,
                        inner.center_bottom() - Vec2::new(0.0, 14.0),
                        Align2::CENTER_BOTTOM,
                        self.t("Click the video to lock cursor for relative mouse"),
                        palette.accent,
                    );
                }

                if surface.hovered()
                    && self.control.is_live()
                    && !(self.relative_pointer() && self.cursor_lock_needs_gesture)
                {
                    // While forwarding, the remote pointer is the one to watch.
                    ui.ctx().set_cursor_icon(CursorIcon::None);
                }
                if surface.clicked() {
                    if !self.control_enabled {
                        self.start_control();
                    } else if self.control.is_live()
                        && self.relative_pointer()
                        && self.cursor_lock_needs_gesture
                    {
                        self.request_cursor_lock();
                    }
                }
            });
    }

    pub(crate) fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        let theme = self.theme;
        egui::Panel::bottom("kvm-status")
            .exact_size(40.0)
            .frame(egui::Frame::NONE.fill(palette.panel))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.top() + 0.5,
                    Stroke::new(1.0, palette.border_soft),
                );
                ui.horizontal_centered(|ui| {
                    ui.add_space(14.0);
                    let video_tone = Tone::for_link(&self.video_state);
                    let video_label = match &self.video_info {
                        Some(info) => truncate(&info.device, 22),
                        None => self.t("Video").to_string(),
                    };
                    widgets::status_pill(ui, &palette, &video_label, video_tone)
                        .on_hover_text(crate::i18n::link_state(self.lang(), &self.video_state));
                    ui.add_space(6.0);
                    let hid_tone = Tone::for_link(&self.hid_state);
                    widgets::status_pill(ui, &palette, self.t("Keyboard"), hid_tone)
                        .on_hover_text(crate::i18n::link_state(self.lang(), &self.hid_state));
                    ui.add_space(6.0);
                    let mouse_tone = if self.mouse_status.is_some() {
                        Tone::Accent
                    } else {
                        Tone::Neutral
                    };
                    let mouse_label = self
                        .lang()
                        .mouse_mode_chip(self.t(self.effective_mouse_mode().label()));
                    widgets::status_pill(ui, &palette, &mouse_label, mouse_tone).on_hover_text(
                        self.mouse_status
                            .map(|status| {
                                self.lang().mouse_status_tip(
                                    self.t(status.topology.label()),
                                    if status.configured {
                                        self.t("configured")
                                    } else {
                                        self.t("waiting for the target")
                                    },
                                    self.t(status.mouse_protocol.label()),
                                    self.t(status.keyboard_protocol.label()),
                                )
                            })
                            .unwrap_or_else(|| self.t("Firmware mouse state unknown").to_string()),
                    );
                    ui.add_space(8.0);
                    vertical_divider(ui, &palette);
                    ui.add_space(8.0);
                    for (label, lit) in [
                        ("CTRL", self.keyboard.modifiers() & 0x11 != 0),
                        ("SHIFT", self.keyboard.modifiers() & 0x22 != 0),
                        ("ALT", self.keyboard.modifiers() & 0x44 != 0),
                        ("META", self.keyboard.modifiers() & 0x88 != 0),
                    ] {
                        widgets::keycap(ui, &palette, label, lit);
                        ui.add_space(3.0);
                    }
                    ui.add_space(5.0);
                    vertical_divider(ui, &palette);
                    ui.add_space(8.0);
                    let led_known = self.led.is_some();
                    let led_state = self.led.unwrap_or_default();
                    for (label, name, on) in [
                        ("NUM", self.t("Num Lock"), led_state.num_lock()),
                        ("CAPS", self.t("Caps Lock"), led_state.caps_lock()),
                        ("SCRL", self.t("Scroll Lock"), led_state.scroll_lock()),
                    ] {
                        let tip = if led_known {
                            self.lang().target_lock_status(
                                name,
                                if on { self.t("ON") } else { self.t("off") },
                            )
                        } else {
                            self.t("Target keyboard LED state unknown").to_string()
                        };
                        widgets::led_keycap(ui, &palette, label, on, led_known).on_hover_text(tip);
                        ui.add_space(3.0);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        if self.control != ControlPhase::Off
                            && widgets::secondary_button(ui, &theme, self.t("Stop control"))
                                .clicked()
                        {
                            self.stop_control();
                        }
                        if let Some(info) = &self.video_info {
                            // Some backends report negotiated fps, not delivered; show the measured rate.
                            let measured = self.frame.fps.round() as u32;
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
                                    .font(FontId::monospace(10.5))
                                    .color(palette.text_dim),
                            );
                        }
                        if self.task.shows_progress() {
                            ui.add(
                                egui::ProgressBar::new(self.task.progress())
                                    .desired_width(120.0)
                                    .desired_height(6.0),
                            );
                        }
                    });
                });
            });
    }

    pub(crate) fn draw_toasts(&mut self, ctx: &Context) {
        self.prune_toasts();
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.theme.palette;
        egui::Area::new(egui::Id::unique("kvm-toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -56.0))
            .interactable(false)
            .show(ctx, |ui| {
                for toast in &self.toasts {
                    let color = palette.state_color(toast.tone);
                    let frame = egui::Frame::NONE
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0, palette.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(14, 9))
                        .shadow(egui::epaint::Shadow {
                            offset: [0, 8],
                            blur: 24,
                            spread: 0,
                            color: Color32::from_black_alpha(120),
                        });
                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, color);
                            ui.label(
                                RichText::new(&toast.text)
                                    .font(FontId::proportional(12.0))
                                    .color(palette.text),
                            );
                        });
                    });
                    ui.add_space(4.0);
                }
            });
    }
}

fn action_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    text: &str,
    enabled: bool,
    primary: bool,
) -> egui::Response {
    let palette = theme.palette;
    let (fill, stroke, color) = if primary && enabled {
        (palette.accent, palette.accent, Color32::WHITE)
    } else {
        (palette.canvas, palette.border, palette.text)
    };
    let button = egui::Button::new(
        RichText::new(text)
            .font(FontId::proportional(13.0))
            .color(color),
    )
    .fill(fill)
    .stroke(Stroke::new(1.0, stroke))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button)
}

fn vertical_divider(ui: &mut egui::Ui, palette: &crate::theme::Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 24.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(1), palette.border);
}

fn menu_trigger(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> egui::Response {
    let palette = theme.palette;
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.text);
    let icon_width = if icon.is_some() { 18.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + icon_width + 34.0, 32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovered = response.hovered();
    let fill = if hovered {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(
            1.0,
            if hovered {
                palette.border
            } else {
                palette.border_soft
            },
        ),
        StrokeKind::Inside,
    );
    let mut x = rect.min.x + 11.0;
    if let Some(icon) = icon {
        widgets::paint_icon(
            ui.painter(),
            Rect::from_min_size(Pos2::new(x, rect.center().y - 8.0), Vec2::splat(16.0)),
            icon,
            if active {
                palette.accent
            } else {
                palette.text_muted
            },
        );
        x += 16.0;
    }
    ui.painter().galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        palette.text,
    );
    widgets::paint_icon(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(rect.right() - 19.0, rect.center().y - 7.0),
            Vec2::splat(14.0),
        ),
        Icon::ChevronDown,
        palette.text_dim,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

/// Small rounded overlay label painted straight onto the video.
fn chip(painter: &egui::Painter, anchor: Pos2, align: Align2, text: &str, color: Color32) {
    let font = FontId::proportional(10.5);
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let padding = Vec2::new(9.0, 5.0);
    let size = galley.size() + padding * 2.0;
    let rect = align.anchor_size(anchor, size);
    let background = Color32::from_rgba_unmultiplied(0, 0, 0, 150);
    painter.rect_filled(rect, CornerRadius::same(6), background);
    painter.galley(rect.min + padding, galley, color);
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let mut result: String = text.chars().take(limit.saturating_sub(1)).collect();
        result.push('…');
        result
    }
}

impl KvmApp {
    pub(crate) fn send_preset(&mut self, index: usize) {
        let Some(preset) = self.config.presets.get(index) else {
            return;
        };
        if preset.chord.is_empty() {
            self.notify_warning(self.t("This preset has no chord yet"));
            return;
        }
        let plan = kvm_core::SendPlan::press_release(preset.name.clone(), preset.chord.payload());
        self.run_plan(plan);
    }

    pub(crate) fn notify_ok(&mut self, text: impl Into<String>) {
        self.push_notice(Tone::Success, text.into());
    }

    pub(crate) fn notify_warning(&mut self, text: impl Into<String>) {
        self.push_notice(Tone::Warning, text.into());
    }
}
