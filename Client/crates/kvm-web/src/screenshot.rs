//! Single-frame PNG screenshot export from the active `<video>` element.
//!
//! Uses a one-shot offscreen `<canvas>` + `toBlob("image/png")` download so the WebGL2
//! zero-copy video pipeline stays completely untouched and no WASM PNG encoder is needed.

#[cfg(target_arch = "wasm32")]
mod web {
    use kvm_ui::PlatformEvent;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;
    use web_sys::{Blob, CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement};

    use crate::bus::EventBus;
    use crate::config_store::trigger_blob_download;

    pub fn capture_video_png(video: Option<HtmlVideoElement>, bus: EventBus) {
        let Some(video) = video else {
            bus.push(PlatformEvent::Screenshot(Err(
                "no video frame is available yet".to_string(),
            )));
            return;
        };
        let width = video.video_width();
        let height = video.video_height();
        if video.ready_state() < 2 || width == 0 || height == 0 {
            bus.push(PlatformEvent::Screenshot(Err(
                "no video frame is available yet".to_string(),
            )));
            return;
        }
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            bus.push(PlatformEvent::Screenshot(Err(
                "missing DOM document".to_string()
            )));
            return;
        };
        let Ok(el) = document.create_element("canvas") else {
            bus.push(PlatformEvent::Screenshot(Err(
                "cannot create offscreen canvas".to_string(),
            )));
            return;
        };
        let Ok(canvas) = el.dyn_into::<HtmlCanvasElement>() else {
            bus.push(PlatformEvent::Screenshot(Err(
                "canvas element conversion failed".to_string(),
            )));
            return;
        };
        canvas.set_width(width);
        canvas.set_height(height);
        let ctx = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok());
        let Some(ctx) = ctx else {
            bus.push(PlatformEvent::Screenshot(Err(
                "cannot obtain 2D canvas context for screenshot".to_string(),
            )));
            return;
        };
        if let Err(err) = ctx.draw_image_with_html_video_element(&video, 0.0, 0.0) {
            bus.push(PlatformEvent::Screenshot(Err(format!(
                "failed to snapshot video frame: {err:?}"
            ))));
            return;
        }

        let filename = format!("kvm-{}.png", local_timestamp());
        let bus_cb = bus.clone();
        let filename_cb = filename.clone();
        let cb = Closure::once(move |blob_opt: Option<Blob>| match blob_opt {
            Some(blob) => match trigger_blob_download(&filename_cb, &blob) {
                Ok(()) => bus_cb.push(PlatformEvent::Screenshot(Ok(filename_cb))),
                Err(msg) => bus_cb.push(PlatformEvent::Screenshot(Err(msg))),
            },
            None => bus_cb.push(PlatformEvent::Screenshot(Err(
                "browser failed to encode PNG screenshot".to_string(),
            ))),
        });

        if let Err(err) = canvas.to_blob_with_type(cb.as_ref().unchecked_ref(), "image/png") {
            bus.push(PlatformEvent::Screenshot(Err(format!(
                "canvas.toBlob failed: {err:?}"
            ))));
            return;
        }
        cb.forget();
    }

    fn local_timestamp() -> String {
        let now = js_sys::Date::new_0();
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.get_full_year(),
            now.get_month() + 1,
            now.get_date(),
            now.get_hours(),
            now.get_minutes(),
            now.get_seconds()
        )
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::capture_video_png;
