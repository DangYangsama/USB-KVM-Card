//! Single-frame PNG screenshot export and clipboard copy from the active `<video>` element.
//!
//! Uses a one-shot offscreen `<canvas>` + `toBlob("image/png")` so the WebGL2 zero-copy
//! video pipeline stays completely untouched and no WASM PNG encoder is needed.

#[cfg(target_arch = "wasm32")]
mod web {
    use js_sys::{Array, Function, Object, Promise, Reflect};
    use kvm_ui::{PlatformEvent, ScreenshotOutcome, ScreenshotTarget};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{Blob, CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement};

    use crate::bus::EventBus;
    use crate::config_store::trigger_blob_download;

    pub fn capture_video_png(
        video: Option<HtmlVideoElement>,
        target: ScreenshotTarget,
        bus: EventBus,
    ) {
        let canvas = match snapshot_to_canvas(video) {
            Ok(canvas) => canvas,
            Err(message) => {
                bus.push(PlatformEvent::Screenshot(Err(message)));
                return;
            }
        };

        match target {
            ScreenshotTarget::QuickSave { .. } => save_via_download(canvas, bus),
            ScreenshotTarget::CopyToClipboard => copy_canvas_to_clipboard(canvas, bus),
            ScreenshotTarget::SaveAs { .. } => save_via_picker_or_download(canvas, bus),
        }
    }

    fn snapshot_to_canvas(video: Option<HtmlVideoElement>) -> Result<HtmlCanvasElement, String> {
        let video = video.ok_or_else(|| "no video frame is available yet".to_string())?;
        let width = video.video_width();
        let height = video.video_height();
        if video.ready_state() < 2 || width == 0 || height == 0 {
            return Err("no video frame is available yet".to_string());
        }
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or_else(|| "missing DOM document".to_string())?;
        let el = document
            .create_element("canvas")
            .map_err(|_| "cannot create offscreen canvas".to_string())?;
        let canvas = el
            .dyn_into::<HtmlCanvasElement>()
            .map_err(|_| "canvas element conversion failed".to_string())?;
        canvas.set_width(width);
        canvas.set_height(height);
        let ctx = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok())
            .ok_or_else(|| "cannot obtain 2D canvas context for screenshot".to_string())?;
        ctx.draw_image_with_html_video_element(&video, 0.0, 0.0)
            .map_err(|err| format!("failed to snapshot video frame: {err:?}"))?;
        Ok(canvas)
    }

    fn canvas_png_promise(canvas: &HtmlCanvasElement) -> Promise {
        let canvas = canvas.clone();
        Promise::new(&mut move |resolve, reject| {
            let resolve = resolve.clone();
            let reject_cb = reject.clone();
            let cb = Closure::once(move |blob_opt: Option<Blob>| match blob_opt {
                Some(blob) => {
                    let _ = resolve.call1(&JsValue::NULL, &blob);
                }
                None => {
                    let _ = reject_cb.call1(
                        &JsValue::NULL,
                        &JsValue::from_str("browser failed to encode PNG screenshot"),
                    );
                }
            });
            if let Err(err) = canvas.to_blob_with_type(cb.as_ref().unchecked_ref(), "image/png") {
                let _ = reject.call1(&JsValue::NULL, &err);
                return;
            }
            cb.forget();
        })
    }

    fn save_via_download(canvas: HtmlCanvasElement, bus: EventBus) {
        let filename = format!("kvm-{}.png", local_timestamp());
        let promise = canvas_png_promise(&canvas);
        spawn_local(async move {
            match JsFuture::from(promise).await {
                Ok(val) => match val.dyn_into::<Blob>() {
                    Ok(blob) => match trigger_blob_download(&filename, &blob) {
                        Ok(()) => bus.push(PlatformEvent::Screenshot(Ok(
                            ScreenshotOutcome::Saved(filename),
                        ))),
                        Err(msg) => bus.push(PlatformEvent::Screenshot(Err(msg))),
                    },
                    Err(_) => bus.push(PlatformEvent::Screenshot(Err(
                        "browser returned an invalid PNG blob".to_string(),
                    ))),
                },
                Err(err) => bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                    "PNG encoding failed",
                    &err,
                )))),
            }
        });
    }

    /// Copies the PNG snapshot straight to the system clipboard using `ClipboardItem`.
    ///
    /// Passes the `Promise<Blob>` directly into `new ClipboardItem({ "image/png": promise })`
    /// and invokes `navigator.clipboard.write(...)` synchronously within the click gesture so
    /// Chromium preserves user activation across async PNG encoding.
    fn copy_canvas_to_clipboard(canvas: HtmlCanvasElement, bus: EventBus) {
        let Some(window) = web_sys::window() else {
            bus.push(PlatformEvent::Screenshot(Err(
                "window is unavailable".to_string()
            )));
            return;
        };
        let clipboard = window.navigator().clipboard();
        if clipboard.is_undefined() || clipboard.is_null() || !clipboard.is_object() {
            bus.push(PlatformEvent::Screenshot(Err(
                "Clipboard API is unavailable in this context (HTTPS/localhost required)"
                    .to_string(),
            )));
            return;
        }
        let Ok(write_fn_val) = Reflect::get(&clipboard, &JsValue::from_str("write")) else {
            bus.push(PlatformEvent::Screenshot(Err(
                "Clipboard image write is not supported by this browser".to_string(),
            )));
            return;
        };
        let Ok(write_fn) = write_fn_val.dyn_into::<Function>() else {
            bus.push(PlatformEvent::Screenshot(Err(
                "Clipboard image write is not supported by this browser".to_string(),
            )));
            return;
        };
        let Ok(ctor_val) = Reflect::get(&window, &JsValue::from_str("ClipboardItem")) else {
            bus.push(PlatformEvent::Screenshot(Err(
                "ClipboardItem is not supported by this browser".to_string(),
            )));
            return;
        };
        let Ok(clipboard_item_ctor) = ctor_val.dyn_into::<Function>() else {
            bus.push(PlatformEvent::Screenshot(Err(
                "ClipboardItem is not supported by this browser".to_string(),
            )));
            return;
        };

        let blob_promise = canvas_png_promise(&canvas);
        let init_map = Object::new();
        let _ = Reflect::set(&init_map, &JsValue::from_str("image/png"), &blob_promise);
        let ctor_args = Array::of1(&init_map);
        let item = match Reflect::construct(&clipboard_item_ctor, &ctor_args) {
            Ok(item) => item,
            Err(err) => {
                bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                    "ClipboardItem creation failed",
                    &err,
                ))));
                return;
            }
        };
        let items = Array::of1(&item);
        let write_result = match write_fn.call1(&clipboard, &items) {
            Ok(val) => val,
            Err(err) => {
                bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                    "Clipboard write failed",
                    &err,
                ))));
                return;
            }
        };
        let Ok(write_promise) = write_result.dyn_into::<Promise>() else {
            bus.push(PlatformEvent::Screenshot(Ok(ScreenshotOutcome::Copied)));
            return;
        };

        spawn_local(async move {
            match JsFuture::from(write_promise).await {
                Ok(_) => bus.push(PlatformEvent::Screenshot(Ok(ScreenshotOutcome::Copied))),
                Err(err) => bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                    "Clipboard copy failed",
                    &err,
                )))),
            }
        });
    }

    /// Uses Chromium's native `showSaveFilePicker` when available; falls back to instant download.
    fn save_via_picker_or_download(canvas: HtmlCanvasElement, bus: EventBus) {
        let Some(window) = web_sys::window() else {
            save_via_download(canvas, bus);
            return;
        };
        let picker_fn = Reflect::get(&window, &JsValue::from_str("showSaveFilePicker"))
            .ok()
            .and_then(|v| v.dyn_into::<Function>().ok());
        let Some(picker_fn) = picker_fn else {
            save_via_download(canvas, bus);
            return;
        };

        let filename = format!("kvm-{}.png", local_timestamp());
        let options = Object::new();
        let _ = Reflect::set(
            &options,
            &JsValue::from_str("suggestedName"),
            &JsValue::from_str(&filename),
        );
        let accept = Object::new();
        let exts = Array::of1(&JsValue::from_str(".png"));
        let _ = Reflect::set(&accept, &JsValue::from_str("image/png"), &exts);
        let file_type = Object::new();
        let _ = Reflect::set(
            &file_type,
            &JsValue::from_str("description"),
            &JsValue::from_str("PNG image"),
        );
        let _ = Reflect::set(&file_type, &JsValue::from_str("accept"), &accept);
        let types = Array::of1(&file_type);
        let _ = Reflect::set(&options, &JsValue::from_str("types"), &types);

        let picker_promise = match picker_fn
            .call1(&window, &options)
            .and_then(|v| v.dyn_into::<Promise>())
        {
            Ok(p) => p,
            Err(_) => {
                save_via_download(canvas, bus);
                return;
            }
        };

        // Start encoding PNG immediately so the frame matches the moment the user clicked.
        let blob_promise = canvas_png_promise(&canvas);

        spawn_local(async move {
            let handle = match JsFuture::from(picker_promise).await {
                Ok(h) => h,
                Err(err) => {
                    if is_abort_error(&err) {
                        bus.push(PlatformEvent::Screenshot(Err("cancelled".to_string())));
                    } else {
                        bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                            "Save dialog failed",
                            &err,
                        ))));
                    }
                    return;
                }
            };

            let blob = match JsFuture::from(blob_promise)
                .await
                .and_then(|v| v.dyn_into::<Blob>())
            {
                Ok(b) => b,
                Err(err) => {
                    bus.push(PlatformEvent::Screenshot(Err(format_js_error(
                        "PNG encoding failed",
                        &err,
                    ))));
                    return;
                }
            };

            let picked_name = Reflect::get(&handle, &JsValue::from_str("name"))
                .ok()
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(filename);

            if let Err(msg) = write_blob_to_file_handle(&handle, &blob).await {
                bus.push(PlatformEvent::Screenshot(Err(msg)));
                return;
            }
            bus.push(PlatformEvent::Screenshot(Ok(ScreenshotOutcome::Saved(
                picked_name,
            ))));
        });
    }

    async fn write_blob_to_file_handle(handle: &JsValue, blob: &Blob) -> Result<(), String> {
        let create_writable = Reflect::get(handle, &JsValue::from_str("createWritable"))
            .map_err(|err| format_js_error("createWritable missing", &err))?
            .dyn_into::<Function>()
            .map_err(|_| "createWritable is not callable".to_string())?;
        let writable_promise = create_writable
            .call0(handle)
            .map_err(|err| format_js_error("createWritable failed", &err))?
            .dyn_into::<Promise>()
            .map_err(|_| "createWritable did not return a Promise".to_string())?;
        let writable = JsFuture::from(writable_promise)
            .await
            .map_err(|err| format_js_error("cannot open file for writing", &err))?;

        let write_fn = Reflect::get(&writable, &JsValue::from_str("write"))
            .map_err(|err| format_js_error("writable.write missing", &err))?
            .dyn_into::<Function>()
            .map_err(|_| "writable.write is not callable".to_string())?;
        let write_promise = write_fn
            .call1(&writable, blob)
            .map_err(|err| format_js_error("writable.write failed", &err))?
            .dyn_into::<Promise>()
            .map_err(|_| "writable.write did not return a Promise".to_string())?;
        JsFuture::from(write_promise)
            .await
            .map_err(|err| format_js_error("failed writing screenshot", &err))?;

        let close_fn = Reflect::get(&writable, &JsValue::from_str("close"))
            .map_err(|err| format_js_error("writable.close missing", &err))?
            .dyn_into::<Function>()
            .map_err(|_| "writable.close is not callable".to_string())?;
        let close_promise = close_fn
            .call0(&writable)
            .map_err(|err| format_js_error("writable.close failed", &err))?
            .dyn_into::<Promise>()
            .map_err(|_| "writable.close did not return a Promise".to_string())?;
        JsFuture::from(close_promise)
            .await
            .map_err(|err| format_js_error("failed closing screenshot file", &err))?;
        Ok(())
    }

    fn is_abort_error(err: &JsValue) -> bool {
        err.dyn_ref::<web_sys::DomException>()
            .is_some_and(|dom| dom.name() == "AbortError")
    }

    fn format_js_error(prefix: &str, err: &JsValue) -> String {
        if let Some(dom) = err.dyn_ref::<web_sys::DomException>() {
            format!("{prefix}: {} ({})", dom.message(), dom.name())
        } else if let Some(text) = err.as_string() {
            format!("{prefix}: {text}")
        } else {
            format!("{prefix}: {err:?}")
        }
    }

    pub(crate) fn local_timestamp() -> String {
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
#[cfg(target_arch = "wasm32")]
pub(crate) use web::local_timestamp;
