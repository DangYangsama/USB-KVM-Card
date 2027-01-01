//! Native desktop entry point for the USB KVM Card client.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod bus;
mod config_store;
mod fonts;
mod hid;
mod keyhook;
mod plans;
mod platform;
mod recorder;
mod tools;
mod video;
mod winutil;

use kvm_ui::{KvmApp, APP_NAME};
use platform::DesktopBackend;

fn main() -> eframe::Result {
    init_logging();

    // wgpu/DXGI avoids the OpenGL empty-frame race that flashed the client area black.
    let loaded = config_store::load();
    // Read fonts before the window exists; doing it in frame one stalled startup.
    let fonts = fonts::load();
    let bus = bus::EventBus::new();
    if let Some(warning) = &loaded.warning {
        platform::notice(&bus, kvm_ui::Tone::Warning, warning.clone());
    }

    let backend = DesktopBackend::new(bus.clone(), &loaded);
    let mut kvm = KvmApp::new(loaded.config, Box::new(backend)).with_fonts(fonts);

    // Dev aid: `--dialog <name>` or KVM_CARD_DIALOG opens a dialog immediately.
    if let Some(dialog) = dialog_request() {
        match dialog.as_str() {
            "settings" => kvm.open_settings(),
            "text" => kvm.open_text_input(),
            "chord" => kvm.open_custom_chord(),
            other => log::warn!("unknown dialog {other:?}; ignored"),
        }
    }

    let options = native_options();

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |creation| {
            // Let worker threads wake the UI before the first command is queued.
            bus.attach(creation.egui_ctx.clone());
            // CJK glyphs come from a system face read on first use.
            fonts::install_fallback(&creation.egui_ctx);
            kvm.start();
            Ok(Box::new(app::DesktopApp::new(kvm)))
        }),
    )
}

fn native_options() -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1320.0, 840.0])
        .with_min_inner_size([980.0, 620.0])
        .with_title(APP_NAME)
        .with_icon(app::window_icon());
    viewport = viewport.with_app_id("usb-kvm-card");

    eframe::NativeOptions {
        viewport,
        centered: true,
        // Otherwise egui-winit swallows Ctrl+X/C/V; the UI recreates them for text fields.
        clipboard_shortcuts: false,
        // eframe's system-font provider is off; `fonts` installs its own.
        system_font_fallback: false,
        ..Default::default()
    }
}

fn init_logging() {
    // Log target is the bin name: `usb_kvm_card`, not `kvm_desktop`.
    let environment = env_logger::Env::default().default_filter_or("info,usb_kvm_card=debug");
    let mut builder = env_logger::Builder::from_env(environment);
    builder.format_timestamp_millis();
    if builder.try_init().is_err() {
        // A second init is harmless (tests, embedding).
    }
}

fn dialog_request() -> Option<String> {
    if let Ok(value) = std::env::var("KVM_CARD_DIALOG") {
        if !value.trim().is_empty() {
            return Some(value.trim().to_string());
        }
    }
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--dialog" {
            return arguments.next();
        }
        if let Some(value) = argument.strip_prefix("--dialog=") {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_shortcuts_are_left_to_the_remote_control_layer() {
        let options = native_options();
        assert!(
            !options.clipboard_shortcuts,
            "eframe would swallow Ctrl+C/X/V instead of forwarding them"
        );
    }
}
