//! Browser `eframe::App` shell: theme background sync, WebGL2 zero-copy frame upload,
//! captured physical keys + relative pointer delta injection, and clean shutdown.

#[cfg(target_arch = "wasm32")]
mod web {
    use kvm_core::config::ThemePref;
    use kvm_ui::KvmApp;

    use crate::platform::WebHandles;

    pub struct WebApp {
        kvm: KvmApp,
        handles: WebHandles,
        applied_theme: Option<ThemePref>,
    }

    impl WebApp {
        pub fn new(kvm: KvmApp, handles: WebHandles) -> Self {
            Self {
                kvm,
                handles,
                applied_theme: None,
            }
        }
    }

    impl eframe::App for WebApp {
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            let theme = self.kvm.config().interface.theme;
            if self.applied_theme != Some(theme) {
                self.applied_theme = Some(theme);
                sync_browser_theme(theme);
            }

            // Upload newly decoded `<video>` frame straight to the WebGL2 GPU texture before
            // `KvmApp::ui` polls `take_external_frame()` and draws the video viewport.
            self.handles.video.upload_frame_to_gpu(ui, frame.gl());

            self.kvm.ui(ui);
        }

        fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
            // 1. Inject physical keys intercepted by capture-phase DOM listeners.
            self.kvm.inject_captured_keys(raw_input);

            // 2. Inject single-source relative mouse deltas captured under Pointer Lock.
            for delta in self.handles.input.take_relative_deltas() {
                raw_input.events.push(egui::Event::MouseMoved(delta));
            }
        }

        fn on_exit(&mut self, _gl: Option<&glow::Context>) {
            self.kvm.shutdown();
        }
    }

    /// Keeps HTML body background and `<meta name="theme-color">` aligned with dark/light theme.
    fn sync_browser_theme(theme: ThemePref) {
        let palette = kvm_ui::theme::Palette::for_theme(theme);
        let [bg_r, bg_g, bg_b, _] = palette.canvas.to_array();
        let [bar_r, bar_g, bar_b, _] = palette.panel.to_array();
        let bg_hex = format!("#{bg_r:02X}{bg_g:02X}{bg_b:02X}");
        let bar_hex = format!("#{bar_r:02X}{bar_g:02X}{bar_b:02X}");

        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        if let Some(body) = document.body() {
            let _ = body.style().set_property("background", &bg_hex);
        }
        if let Ok(Some(meta)) = document.query_selector("meta[name='theme-color']") {
            let _ = meta.set_attribute("content", &bar_hex);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::WebApp;
