//! WebAssembly entry point for the USB KVM Card browser client.

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

mod app;
mod audio;
mod bus;
mod clipboard;
mod config_store;
mod fonts;
mod hid;
mod input_capture;
mod plans;
mod platform;
mod recorder;
mod screenshot;
mod video;

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!(
        "kvm-web targets wasm32-unknown-unknown. Run `trunk serve` inside Client/crates/kvm-web."
    );
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::spawn_local;
    use web_sys::HtmlCanvasElement;

    eframe::WebLogger::init(log::LevelFilter::Info).ok();

    let web_options = eframe::WebOptions {
        webgl_context_option: eframe::WebGlContextOption::BestFirst,
        ..Default::default()
    };

    spawn_local(async move {
        let Some(window) = web_sys::window() else {
            log::error!("window is unavailable");
            return;
        };
        let Some(document) = window.document() else {
            log::error!("document is unavailable");
            return;
        };
        let Some(canvas) = document
            .get_element_by_id("kvm-canvas")
            .and_then(|el| el.dyn_into::<HtmlCanvasElement>().ok())
        else {
            log::error!("missing <canvas id='kvm-canvas'> in index.html");
            return;
        };

        let loaded = config_store::load();
        let bus = bus::EventBus::new();
        if let Some(warning) = &loaded.warning {
            bus.push(kvm_ui::PlatformEvent::Notice {
                tone: kvm_ui::Tone::Warning,
                text: warning.clone(),
            });
        }

        let (backend, handles) = platform::WebBackend::new(bus.clone(), &loaded, canvas.clone());
        let mut kvm = kvm_ui::KvmApp::new(loaded.config, Box::new(backend));

        let runner = eframe::WebRunner::new();
        let start_result = runner
            .start(
                canvas,
                web_options,
                Box::new(move |creation| {
                    let ctx = creation.egui_ctx.clone();
                    bus.attach(ctx.clone());
                    // Fetch Noto Sans SC subset in the background so startup never blocks.
                    fonts::fetch_and_install_cjk(ctx);
                    kvm.start();
                    hide_loading_overlay();
                    Ok(Box::new(app::WebApp::new(kvm, handles)))
                }),
            )
            .await;

        if let Err(err) = start_result {
            log::error!("failed to start eframe WebRunner: {err:?}");
            show_startup_error(&format!("Failed to start WebGL2 client: {err:?}"));
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn hide_loading_overlay() {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("kvm-loading"))
    {
        el.set_class_name("hidden");
    }
}

#[cfg(target_arch = "wasm32")]
fn show_startup_error(message: &str) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("kvm-loading-status"))
    {
        el.set_text_content(Some(message));
    }
}
