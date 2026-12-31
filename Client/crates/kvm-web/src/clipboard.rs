//! Async clipboard read via `navigator.clipboard.readText()` with graceful fallback guidance.

#[cfg(target_arch = "wasm32")]
mod web {
    use kvm_ui::{PlatformEvent, Tone};
    use wasm_bindgen_futures::{spawn_local, JsFuture};

    use crate::bus::EventBus;

    pub fn read_text(bus: EventBus) {
        let Some(window) = web_sys::window() else {
            bus.push(PlatformEvent::Clipboard(None));
            return;
        };
        let clipboard = window.navigator().clipboard();
        if clipboard.is_undefined() || clipboard.is_null() || !clipboard.is_object() {
            bus.push(PlatformEvent::Notice {
                tone: Tone::Warning,
                text: "Clipboard API unavailable; press Ctrl+V directly in the text box"
                    .to_string(),
            });
            bus.push(PlatformEvent::Clipboard(None));
            return;
        }
        let promise = clipboard.read_text();
        spawn_local(async move {
            match JsFuture::from(promise).await {
                Ok(val) => {
                    let text = val.as_string().filter(|s| !s.is_empty());
                    bus.push(PlatformEvent::Clipboard(text));
                }
                Err(err) => {
                    log::debug!("clipboard readText denied: {err:?}");
                    bus.push(PlatformEvent::Notice {
                        tone: Tone::Warning,
                        text: "Clipboard permission denied; press Ctrl+V directly in the text box"
                            .to_string(),
                    });
                    bus.push(PlatformEvent::Clipboard(None));
                }
            }
        });
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::read_text;
