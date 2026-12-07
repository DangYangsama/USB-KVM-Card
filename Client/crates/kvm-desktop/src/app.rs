//! The `eframe` shell: window, icon, title-bar theming and shutdown order.

use std::sync::Arc;

use kvm_core::config::ThemePref;
use kvm_ui::KvmApp;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub struct DesktopApp {
    kvm: KvmApp,
    /// Theme currently shown in the native title bar; `None` until applied.
    applied_theme: Option<ThemePref>,
}

impl DesktopApp {
    pub fn new(kvm: KvmApp) -> Self {
        Self {
            kvm,
            applied_theme: None,
        }
    }
}

impl eframe::App for DesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Re-apply whenever the theme changes, or a stale caption stays behind.
        let theme = self.kvm.config().interface.theme;
        if self.applied_theme != Some(theme) {
            self.applied_theme = Some(theme);
            apply_titlebar(frame, theme);
        }
        self.kvm.ui(ui);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.kvm.inject_captured_keys(raw_input);
    }

    fn on_exit(&mut self) {
        // Release held keys, persist prefs, stop workers; joins are bounded.
        self.kvm.shutdown();
    }
}

/// Paint the native caption with the palette so chrome matches the interface.
fn apply_titlebar(frame: &eframe::Frame, theme: ThemePref) {
    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as *mut core::ffi::c_void;
    // Win10 2004+/Win11 understand these; older builds keep their default caption.
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;

    let palette = kvm_ui::theme::Palette::for_theme(theme);
    let enabled: u32 = u32::from(theme == ThemePref::Dark);

    // SAFETY: `hwnd` comes from the live window handle owned by eframe.
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &enabled as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        for (attribute, value) in [
            (DWMWA_CAPTION_COLOR, palette.panel),
            (DWMWA_BORDER_COLOR, palette.border),
            (DWMWA_TEXT_COLOR, palette.text),
        ] {
            let colorref = colorref(value);
            let _ = DwmSetWindowAttribute(
                hwnd,
                attribute,
                &colorref as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

/// Convert sRGB to the `COLORREF` DWM expects (`0x00BBGGRR`).
fn colorref(color: egui::Color32) -> u32 {
    let [red, green, blue, _] = color.to_array();
    (blue as u32) << 16 | (green as u32) << 8 | red as u32
}

/// Icon decoded from the same `.ico` embedded in the exe, so both stay in sync.
pub fn window_icon() -> Arc<egui::IconData> {
    const ICON: &[u8] = include_bytes!("../assets/usb-kvm-card.ico");
    let image = image::load_from_memory(ICON)
        .expect("embedded application icon must be a valid icon file")
        .into_rgba8();
    let (width, height) = image.dimensions();
    Arc::new(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_colours_use_colorref_order() {
        // Windows expects 0x00BBGGRR, not the sRGB order.
        assert_eq!(
            colorref(egui::Color32::from_rgb(0x10, 0x14, 0x19)),
            0x0019_1410
        );
        assert_eq!(
            colorref(egui::Color32::from_rgb(0xFC, 0xFD, 0xFE)),
            0x00FE_FDFC
        );
    }

    #[test]
    fn the_window_icon_comes_from_the_embedded_ico_at_full_size() {
        let icon = window_icon();
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), (256 * 256 * 4) as usize);
        // Rounded corners stay transparent; the centre of the screen is opaque.
        assert_eq!(&icon.rgba[0..4], &[0, 0, 0, 0]);
        let centre = (128 * 256 + 128) * 4;
        assert_eq!(icon.rgba[centre + 3], 255);
    }
}
