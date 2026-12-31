//! Desktop backend: turns UI commands into worker work and maps their events back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TrySendError};
use std::sync::Arc;

use kvm_core::config::Config;
use kvm_core::protocol::{self, ReplyKind};
use kvm_ui::{
    CapturedKey, PlatformBackend, PlatformCommand, PlatformEvent, Tone, VideoDevice, VideoFrame,
};

use crate::audio::{AudioCommand, AudioService};
use crate::bus::EventBus;
use crate::config_store::{self, Loaded, Writer};
use crate::hid::{HidCommand, HidService};
use crate::keyhook::KeyboardCapture;
use crate::plans::{PlanCommand, PlanService};
use crate::video::{VideoCommand, VideoService};
use crate::{tools, winutil};

pub struct DesktopBackend {
    bus: EventBus,
    hid: HidService,
    plans: PlanService,
    video: VideoService,
    audio: AudioService,
    active_video_name: Option<String>,
    config: Writer,
    capture_events: Sender<CapturedKey>,
    captured: Receiver<CapturedKey>,
    capture: Option<KeyboardCapture>,
    /// True while a config import dialog is open, so a second click cannot open another.
    importing: Arc<AtomicBool>,
    shutting_down: bool,
}

impl DesktopBackend {
    pub fn new(bus: EventBus, loaded: &Loaded) -> Self {
        let hid = HidService::spawn(bus.clone());
        let plans = PlanService::spawn(bus.clone(), hid.sender());
        let video = VideoService::spawn(bus.clone());
        let audio = AudioService::spawn(bus.clone());
        let notify_bus = bus.clone();
        let config = Writer::spawn(
            loaded.path.clone(),
            loaded.origin.protection(),
            move |result| notify_bus.push(PlatformEvent::ConfigSaved(result)),
        );
        if config.is_protected() {
            log::info!("the existing configuration file will not be replaced automatically");
        }
        let (capture_events, captured) = mpsc::channel();
        Self {
            bus,
            hid,
            plans,
            video,
            audio,
            active_video_name: None,
            config,
            capture_events,
            captured,
            capture: None,
            importing: Arc::new(AtomicBool::new(false)),
            shutting_down: false,
        }
    }

    fn queue_hid(&mut self, command: HidCommand) {
        if self.hid.try_send(command).is_err() {
            self.bus.push(PlatformEvent::SendFailed(
                "the HID writer is overloaded".to_string(),
            ));
        }
    }

    /// Installs or removes the global hook; a failure keeps the normal window input path.
    fn set_keyboard_capture(&mut self, enable: bool) {
        if enable {
            if self.capture.is_some() {
                return;
            }
            match KeyboardCapture::install(self.capture_events.clone(), self.bus.clone()) {
                Ok(capture) => {
                    self.capture = Some(capture);
                    log::info!("local keyboard captured");
                }
                Err(error) => {
                    log::warn!("keyboard capture is unavailable: Windows error {error}");
                    self.bus.push(PlatformEvent::Notice {
                        tone: Tone::Warning,
                        text: format!(
                            "The local keyboard could not be captured (Windows error {error}); \
                             shortcuts such as Win+E still reach this PC"
                        ),
                    });
                }
            }
        } else {
            if self.capture.is_some() {
                log::info!("local keyboard released");
            }
            self.capture = None;
            // Drop keys suppressed just before the session ended.
            self.captured.try_iter().for_each(drop);
        }
    }

    fn screenshot(&mut self) {
        let Some(snapshot) = self.video.snapshot() else {
            self.bus.push(PlatformEvent::Screenshot(Err(
                "no video frame is available yet".to_string(),
            )));
            return;
        };
        let bus = self.bus.clone();
        std::thread::Builder::new()
            .name("kvm-screenshot".to_string())
            .spawn(move || {
                let file_name = format!("kvm-{}.png", winutil::local_timestamp());
                let dialog = rfd::FileDialog::new()
                    .set_title("Save screenshot")
                    .set_directory(config_store::screenshot_dir())
                    .set_file_name(&file_name)
                    .add_filter("PNG image", &["png"]);
                let Some(path) = dialog.save_file() else {
                    bus.push(PlatformEvent::Screenshot(Err("cancelled".to_string())));
                    return;
                };
                let result = image::save_buffer_with_format(
                    &path,
                    &snapshot.rgb,
                    snapshot.width,
                    snapshot.height,
                    image::ExtendedColorType::Rgb8,
                    image::ImageFormat::Png,
                );
                match result {
                    Ok(()) => bus.push(PlatformEvent::Screenshot(Ok(path.display().to_string()))),
                    Err(error) => bus.push(PlatformEvent::Screenshot(Err(format!(
                        "cannot write {}: {error}",
                        path.display()
                    )))),
                }
            })
            .map(|_| ())
            .unwrap_or_else(|error| {
                self.bus.push(PlatformEvent::Screenshot(Err(format!(
                    "cannot start the save dialog: {error}"
                ))));
            });
    }

    /// Run one import per thread; a guard stops two dialogs fighting over modal state.
    fn import_config<F>(&mut self, work: F)
    where
        F: FnOnce(&EventBus) + Send + 'static,
    {
        if self.importing.swap(true, Ordering::SeqCst) {
            self.bus.push(PlatformEvent::Notice {
                tone: Tone::Warning,
                text: "A configuration import is already open".to_string(),
            });
            return;
        }
        let bus = self.bus.clone();
        let guard = Arc::clone(&self.importing);
        let handle = std::thread::Builder::new()
            .name("kvm-import".to_string())
            .spawn(move || {
                // The guard is released on every path out of this thread.
                let _guard = ImportGuard(guard);
                work(&bus);
            });
        if let Err(error) = handle {
            self.importing.store(false, Ordering::SeqCst);
            self.bus.push(PlatformEvent::ConfigImportFailed(format!(
                "cannot open the file dialog: {error}"
            )));
        }
    }

    /// JSON import: the shared format, so desktop and Web configs are interchangeable.
    fn import_json(&mut self) {
        self.import_config(|bus| {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Import a config.json")
                .add_filter("JSON configuration", &["json"])
                .pick_file()
            else {
                return;
            };
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    bus.push(PlatformEvent::ConfigImportFailed(format!(
                        "cannot read {}: {error}",
                        path.display()
                    )));
                    return;
                }
            };
            match Config::from_json(&text) {
                Ok(config) => {
                    let mut report = kvm_core::config::MigrationReport::default();
                    report.notes.push(format!(
                        "Imported {} (schema version {}).",
                        path.display(),
                        config.schema_version
                    ));
                    report.notes.push(format!(
                        "{} shortcut preset(s) available.",
                        config.presets.len()
                    ));
                    bus.push(PlatformEvent::ConfigImported {
                        config: Box::new(config),
                        report: Box::new(report),
                    });
                }
                Err(error) => bus.push(PlatformEvent::ConfigImportFailed(format!(
                    "{} is not a supported configuration: {error}",
                    path.display()
                ))),
            }
        });
    }

    fn export_config(&mut self, config: Config) {
        let bus = self.bus.clone();
        let handle = std::thread::Builder::new()
            .name("kvm-config-export".to_string())
            .spawn(move || {
                let dialog = rfd::FileDialog::new()
                    .set_title("Export the configuration")
                    .set_file_name(kvm_core::config::FILE_NAME)
                    .add_filter("JSON configuration", &["json"]);
                let Some(path) = dialog.save_file() else {
                    return;
                };
                let result = config
                    .to_json()
                    .map_err(|error| error.to_string())
                    .and_then(|text| {
                        std::fs::write(&path, text)
                            .map_err(|error| format!("cannot write {}: {error}", path.display()))
                    });
                match result {
                    Ok(()) => bus.push(PlatformEvent::Notice {
                        tone: Tone::Success,
                        text: format!("Configuration exported to {}", path.display()),
                    }),
                    Err(message) => bus.push(PlatformEvent::Notice {
                        tone: Tone::Danger,
                        text: format!("Configuration not exported: {message}"),
                    }),
                }
            });
        if let Err(error) = handle {
            self.bus.push(PlatformEvent::Notice {
                tone: Tone::Danger,
                text: format!("cannot open the save dialog: {error}"),
            });
        }
    }

    fn shutdown_services(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.capture = None;
        self.plans.shutdown();
        self.audio.shutdown();
        self.video.shutdown();
        self.hid.shutdown();
        // Last: the worker flushes the configuration chosen just before exit.
        self.config.shutdown();
    }
}

/// Releases the import guard however the import thread ends.
struct ImportGuard(Arc<AtomicBool>);

impl Drop for ImportGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl PlatformBackend for DesktopBackend {
    fn send(&mut self, command: PlatformCommand) {
        match command {
            PlatformCommand::ConnectHid | PlatformCommand::ConnectHidInteractive => {
                self.queue_hid(HidCommand::Open)
            }
            PlatformCommand::DisconnectHid => self.queue_hid(HidCommand::Close),
            PlatformCommand::SendPayloads(payloads) => {
                for payload in payloads {
                    match self.hid.try_send(HidCommand::Send(payload)) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            self.bus.push(PlatformEvent::SendFailed(
                                "the HID write queue is full".to_string(),
                            ));
                            break;
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            self.bus.push(PlatformEvent::SendFailed(
                                "the HID writer stopped".to_string(),
                            ));
                            break;
                        }
                    }
                }
            }
            PlatformCommand::SendRelease { position } => {
                // Bypasses the depth limit; only requested when the normal queue overflowed.
                self.hid.sender().send_release(position);
            }
            PlatformCommand::Query(kind) => {
                let payload = match kind {
                    ReplyKind::LedState => protocol::query_led_state(),
                    ReplyKind::UsbSwitchStatus => protocol::query_usb_switch(),
                    ReplyKind::MouseConfig => protocol::query_mouse_config(),
                };
                self.queue_hid(HidCommand::Query { payload, kind });
            }
            PlatformCommand::McuReset => self.queue_hid(HidCommand::ResetMcu),
            PlatformCommand::UsbSwitch(mode) => {
                // The delayed confirm query lives in the HID worker, so `usb.busy` cannot stick.
                if self.hid.try_send(HidCommand::UsbSwitch(mode)).is_err() {
                    self.bus.push(PlatformEvent::QueryFailed {
                        kind: ReplyKind::UsbSwitchStatus,
                        message: "the HID write queue is full; the switch was not sent".to_string(),
                    });
                }
            }
            PlatformCommand::RefreshVideoDevices => {
                let _ = self.video.try_send(VideoCommand::Enumerate);
            }
            PlatformCommand::ListVideoModes {
                device_index,
                device_name,
            } => {
                let _ = self.video.try_send(VideoCommand::ListModes {
                    index: device_index,
                    name: device_name,
                });
            }
            PlatformCommand::ConnectVideo {
                device,
                mode,
                format,
            } => {
                let VideoDevice { index, name } = device;
                self.active_video_name = Some(name.clone());
                let _ = self.video.try_send(VideoCommand::Start {
                    index,
                    name,
                    mode,
                    format,
                });
            }
            PlatformCommand::DisconnectVideo => {
                self.active_video_name = None;
                let _ = self.video.try_send(VideoCommand::Stop);
            }
            PlatformCommand::RefreshAudioDevices => {
                self.audio.try_send(AudioCommand::RefreshDevices);
            }
            PlatformCommand::SetAudioMonitor {
                enabled,
                device_index,
                volume,
            } => {
                self.audio.try_send(AudioCommand::SetMonitor {
                    enabled,
                    device_index,
                    volume,
                    active_video_name: self.active_video_name.clone(),
                });
            }
            PlatformCommand::RunPlan(plan) => {
                if self.plans.try_send(PlanCommand::Run(plan)).is_err() {
                    self.bus
                        .push(PlatformEvent::TaskFinished(kvm_ui::TaskOutcome::Failed {
                            sent: 0,
                            total: 0,
                            message: "an input task is already running".to_string(),
                        }));
                }
            }
            PlatformCommand::CancelPlan => {
                let _ = self.plans.try_send(PlanCommand::Cancel);
            }
            PlatformCommand::Screenshot => self.screenshot(),
            PlatformCommand::SaveConfig(config) => self.config.save(*config, false),
            PlatformCommand::SaveConfigExplicit(config) => self.config.save(*config, true),
            PlatformCommand::ImportJsonConfig => self.import_json(),
            PlatformCommand::ExportJsonConfig(config) => self.export_config(*config),
            PlatformCommand::ReadClipboard => {
                let bus = self.bus.clone();
                let _ = std::thread::Builder::new()
                    .name("kvm-clipboard".to_string())
                    .spawn(move || bus.push(PlatformEvent::Clipboard(winutil::read_text())));
            }
            PlatformCommand::OpenSystemTool(tool) => tools::launch(tool, &self.bus),
            PlatformCommand::SetKeyboardCapture(enable) => self.set_keyboard_capture(enable),
            // Fullscreen and cursor grab are handled by eframe ViewportCommand on native desktop.
            PlatformCommand::SetFullscreen(_) | PlatformCommand::SetCursorLock(_) => {}
            PlatformCommand::Shutdown => self.shutdown_services(),
        }
    }

    fn poll_events(&mut self) -> Vec<PlatformEvent> {
        self.bus.drain()
    }

    fn take_frame(&mut self) -> Option<VideoFrame> {
        self.video.take_frame()
    }

    fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
        self.captured.try_iter().collect()
    }

    fn host_lock_state(&self) -> Option<kvm_core::LedState> {
        Some(winutil::host_lock_state())
    }
}

impl Drop for DesktopBackend {
    fn drop(&mut self) {
        self.shutdown_services();
    }
}

/// Send a notice through the bus, e.g. for startup warnings.
pub fn notice(bus: &EventBus, tone: Tone, text: impl Into<String>) {
    bus.push(PlatformEvent::Notice {
        tone,
        text: text.into(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::ConfigOrigin;

    #[test]
    fn the_backend_keeps_an_unreadable_configuration_protected() {
        // The protection lives in the writer, which decides whether the disk file may be replaced.
        let dir = std::env::temp_dir().join(format!("kvm-platform-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("config.json");
        std::fs::write(&path, "{ broken").expect("write");

        let loaded = config_store::load_from(&path);
        let mut writer = Writer::spawn(path.clone(), loaded.origin.protection(), |_| {});
        assert!(writer.is_protected());
        writer.save(Config::default(), false);
        writer.shutdown();
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "{ broken",
            "closing the window replaced a configuration it could not read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clean_startup_leaves_nothing_protected() {
        let dir = std::env::temp_dir().join(format!("kvm-platform-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let loaded = config_store::load_from(&dir.join("config.json"));
        assert_eq!(loaded.origin, ConfigOrigin::Missing);
        assert!(loaded.origin.protection().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
