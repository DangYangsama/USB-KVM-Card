//! Web platform backend: routes `PlatformCommand`s to WebHID, WebGL2 video, Web Audio,
//! `localStorage`, Clipboard, Screenshot, and DOM input capture.

use kvm_ui::PlatformCapabilities;

/// Capabilities declared by the browser shell (`kvm-web`).
pub const fn web_capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        local_tools: false,
        window_resize: false,
        video_format_selection: false,
        hid_user_gesture: true,
        keyboard_lock_in_fullscreen: true,
        audio_monitoring: true,
        capture_directory: false,
        video_recording: true,
        recording_format_selection: true,
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use kvm_ui::{
        CapturedKey, ExternalVideoFrame, PlatformBackend, PlatformCapabilities, PlatformCommand,
        PlatformEvent, VideoFrame,
    };
    use web_sys::HtmlCanvasElement;

    use super::web_capabilities;
    use crate::audio::WebAudioService;
    use crate::bus::EventBus;
    use crate::clipboard;
    use crate::config_store::{Loaded, WebConfigWriter};
    use crate::hid::WebHidService;
    use crate::input_capture::WebInputCapture;
    use crate::plans::WebPlanRunner;
    use crate::recorder::{WebRecorderService, WebRecordingRequest};
    use crate::screenshot;
    use crate::video::WebVideoService;

    /// Handles shared between `WebBackend` (owned by `KvmApp`) and `WebApp` (the `eframe::App` shell).
    #[derive(Clone)]
    pub struct WebHandles {
        pub video: WebVideoService,
        pub input: WebInputCapture,
    }

    pub struct WebBackend {
        bus: EventBus,
        hid: WebHidService,
        plans: WebPlanRunner,
        video: WebVideoService,
        audio: WebAudioService,
        recorder: WebRecorderService,
        config: WebConfigWriter,
        input: WebInputCapture,
        shutting_down: bool,
    }

    impl WebBackend {
        pub fn new(
            bus: EventBus,
            loaded: &Loaded,
            canvas: HtmlCanvasElement,
        ) -> (Self, WebHandles) {
            let hid = WebHidService::new(bus.clone());
            let plans = WebPlanRunner::new(bus.clone(), hid.clone());
            let video = WebVideoService::new(bus.clone());
            let audio = WebAudioService::new(bus.clone());
            let recorder = WebRecorderService::new(bus.clone());
            let config = WebConfigWriter::new(loaded.origin.protection(), bus.clone());
            let input = WebInputCapture::install(bus.clone(), canvas);

            // Hot-plugging a USB capture card refreshes audio inputs alongside video inputs.
            let audio_for_hotplug = audio.clone();
            video.set_device_change_hook(move || {
                audio_for_hotplug.refresh_devices();
            });

            // Release held HID keys and stop media tracks if the browser tab is closed/reloaded.
            let hid_for_unload = hid.clone();
            let recorder_for_unload = recorder.clone();
            let audio_for_unload = audio.clone();
            let video_for_unload = video.clone();
            input.set_unload_hook(move || {
                hid_for_unload.shutdown_release();
                recorder_for_unload.shutdown();
                audio_for_unload.shutdown();
                video_for_unload.shutdown();
            });

            let handles = WebHandles {
                video: video.clone(),
                input: input.clone(),
            };
            let backend = Self {
                bus,
                hid,
                plans,
                video,
                audio,
                recorder,
                config,
                input,
                shutting_down: false,
            };
            (backend, handles)
        }

        fn shutdown_services(&mut self) {
            if self.shutting_down {
                return;
            }
            self.shutting_down = true;
            self.plans.shutdown();
            self.recorder.shutdown();
            self.audio.shutdown();
            self.video.shutdown();
            self.hid.shutdown_release();
            self.input.shutdown();
        }
    }

    impl PlatformBackend for WebBackend {
        fn capabilities(&self) -> PlatformCapabilities {
            web_capabilities()
        }

        fn send(&mut self, command: PlatformCommand) {
            match command {
                PlatformCommand::ConnectHid => self.hid.connect_silent(),
                PlatformCommand::ConnectHidInteractive => self.hid.connect_interactive(),
                PlatformCommand::DisconnectHid => self.hid.disconnect(),
                PlatformCommand::SendPayloads(payloads) => self.hid.send_payloads(payloads),
                PlatformCommand::SendRelease { position } => self.hid.send_release(position),
                PlatformCommand::Query(kind) => self.hid.query(kind),
                PlatformCommand::McuReset => self.hid.reset_mcu(),
                PlatformCommand::UsbSwitch(mode) => self.hid.usb_switch(mode),
                PlatformCommand::RefreshVideoDevices => self.video.refresh_devices(true),
                PlatformCommand::ListVideoModes {
                    device_index,
                    device_name,
                } => self.video.list_modes(device_index, device_name),
                PlatformCommand::ConnectVideo { device, mode, .. } => {
                    self.recorder.stop();
                    self.video.connect(device, mode);
                }
                PlatformCommand::DisconnectVideo => {
                    self.recorder.stop();
                    self.video.disconnect();
                }
                PlatformCommand::RefreshAudioDevices => self.audio.refresh_devices(),
                PlatformCommand::SetAudioMonitor {
                    enabled,
                    device_index,
                    volume,
                } => {
                    let group_id = self.video.active_group_id();
                    self.audio
                        .set_monitor(enabled, device_index, volume, group_id);
                }
                PlatformCommand::RunPlan(plan) => self.plans.run(*plan),
                PlatformCommand::CancelPlan => self.plans.cancel(),
                PlatformCommand::Screenshot(target) => {
                    screenshot::capture_video_png(
                        self.video.active_video_element(),
                        target,
                        self.bus.clone(),
                    );
                }
                PlatformCommand::PickCaptureDirectory
                | PlatformCommand::OpenCaptureDirectory { .. } => {
                    // Hidden by `capabilities().capture_directory == false`.
                }
                PlatformCommand::StartRecording {
                    include_audio,
                    audio_device_index,
                    format,
                    ..
                } => {
                    let stream = self.video.active_stream();
                    let resolution = self.video.active_resolution();
                    let group_id = self.video.active_group_id();
                    self.recorder.start(WebRecordingRequest {
                        video_stream: stream,
                        resolution,
                        audio: self.audio.clone(),
                        active_video_group_id: group_id,
                        include_audio,
                        audio_device_index,
                        format,
                    });
                }
                PlatformCommand::StopRecording => self.recorder.stop(),
                PlatformCommand::SaveConfig(config) => self.config.save(&config, false),
                PlatformCommand::SaveConfigExplicit(config) => self.config.save(&config, true),
                PlatformCommand::ImportJsonConfig => self.config.import_json(),
                PlatformCommand::ExportJsonConfig(config) => self.config.export_json(&config),
                PlatformCommand::ReadClipboard => clipboard::read_text(self.bus.clone()),
                PlatformCommand::OpenSystemTool(_) => {
                    // Hidden by `capabilities().local_tools == false`.
                }
                PlatformCommand::SetKeyboardCapture(enable) => {
                    self.input.set_keyboard_capture(enable);
                }
                PlatformCommand::SetFullscreen(enable) => self.input.set_fullscreen(enable),
                PlatformCommand::SetCursorLock(enable) => self.input.set_cursor_lock(enable),
                PlatformCommand::Shutdown => self.shutdown_services(),
            }
        }

        fn poll_events(&mut self) -> Vec<PlatformEvent> {
            self.bus.drain()
        }

        fn take_frame(&mut self) -> Option<VideoFrame> {
            // Web client renders strictly via WebGL2 zero-copy `take_external_frame()`.
            None
        }

        fn take_external_frame(&mut self) -> Option<ExternalVideoFrame> {
            self.video.current_external_frame()
        }

        fn take_captured_keys(&mut self) -> Vec<CapturedKey> {
            self.input.take_captured_keys()
        }

        fn host_lock_state(&self) -> Option<kvm_core::LedState> {
            self.input.host_lock_state()
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{WebBackend, WebHandles};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_capabilities_match_browser_feature_set() {
        let caps = web_capabilities();
        assert!(!caps.local_tools);
        assert!(!caps.window_resize);
        assert!(!caps.video_format_selection);
        assert!(caps.hid_user_gesture);
        assert!(caps.keyboard_lock_in_fullscreen);
        assert!(caps.audio_monitoring);
        assert!(!caps.capture_directory);
        assert!(caps.video_recording);
        assert!(caps.recording_format_selection);
    }
}
