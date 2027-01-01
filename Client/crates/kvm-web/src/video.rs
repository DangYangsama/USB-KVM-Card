//! UVC video capture via `getUserMedia` + WebGL2 zero-copy GPU texture upload (`texImage2D(video)`).
//!
//! Pure device-table & mode-ladder filtering logic is platform-independent and unit-tested on host;
//! browser DOM/WebGL2 integration is compiled under `#[cfg(target_arch = "wasm32")]`.

use kvm_ui::{VideoDevice, VideoMode};

/// Standard UVC resolution/frame-rate ladder intersected against `track.getCapabilities()`.
const STANDARD_RESOLUTIONS: &[(u32, u32)] = &[
    (3840, 2160),
    (2560, 1440),
    (1920, 1080),
    (1600, 1200),
    (1600, 900),
    (1366, 768),
    (1280, 1024),
    (1280, 800),
    (1280, 720),
    (1024, 768),
    (800, 600),
    (640, 480),
];

const STANDARD_FPS: &[u32] = &[60, 50, 30, 25, 15];

/// Browser video device entry mapping UI `index: u32` to Web `deviceId` and USB `groupId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoDeviceEntry {
    pub index: u32,
    pub device_id: String,
    pub group_id: String,
    pub name: String,
}

impl VideoDeviceEntry {
    pub fn to_ui(&self) -> VideoDevice {
        VideoDevice::new(self.index, self.name.clone())
    }
}

/// Capability bounds extracted from `MediaStreamTrack.getCapabilities()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityRange {
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
    pub min_fps: u32,
    pub max_fps: u32,
}

/// Generates candidate `(width, height, fps)` modes (largest first) from track capability bounds.
pub fn modes_from_capabilities(
    range: Option<CapabilityRange>,
    active: Option<VideoMode>,
) -> Vec<VideoMode> {
    let mut modes = Vec::new();
    let bounds = range.unwrap_or(CapabilityRange {
        min_width: 640,
        max_width: 1920,
        min_height: 480,
        max_height: 1080,
        min_fps: 15,
        max_fps: 60,
    });

    for &(w, h) in STANDARD_RESOLUTIONS {
        if w < bounds.min_width
            || w > bounds.max_width
            || h < bounds.min_height
            || h > bounds.max_height
        {
            continue;
        }
        let mut added_any_fps = false;
        for &fps in STANDARD_FPS {
            if fps >= bounds.min_fps && fps <= bounds.max_fps {
                modes.push(VideoMode::new(w, h, fps));
                added_any_fps = true;
            }
        }
        if !added_any_fps && bounds.max_fps > 0 {
            modes.push(VideoMode::new(w, h, bounds.max_fps));
        }
    }

    if let Some(current) = active {
        if current.width > 0
            && current.height > 0
            && !modes.iter().any(|m| {
                m.width == current.width && m.height == current.height && m.fps == current.fps
            })
        {
            modes.push(current);
        }
    }

    modes.sort_by(|a, b| {
        let area_a = u64::from(a.width) * u64::from(a.height);
        let area_b = u64::from(b.width) * u64::from(b.height);
        area_b
            .cmp(&area_a)
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| b.fps.cmp(&a.fps))
    });
    modes.dedup();
    modes
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use glow::HasContext as _;
    use js_sys::{Array, Function, Object, Reflect};
    use kvm_core::LinkState;
    use kvm_ui::{ExternalVideoFrame, PlatformEvent, VideoDevice, VideoInfo, VideoMode};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{
        HtmlVideoElement, MediaDeviceInfo, MediaDeviceKind, MediaStream, MediaStreamConstraints,
        MediaStreamTrack, VisibilityState,
    };

    use super::{modes_from_capabilities, CapabilityRange, VideoDeviceEntry};
    use crate::bus::EventBus;

    /// WebGL pixel-store parameter constants (not all re-exported on desktop `glow`).
    const UNPACK_FLIP_Y_WEBGL: u32 = 0x9240;
    const UNPACK_PREMULTIPLY_ALPHA_WEBGL: u32 = 0x9241;

    thread_local! {
        /// Maps the managed `egui::TextureId` to its resolved `glow::Texture` discovered via
        /// `egui_glow::Painter::texture(id)` on the first paint frame.
        static RESOLVED_GL_TEXTURE: RefCell<Option<(egui::TextureId, glow::Texture)>> =
            const { RefCell::new(None) };
    }

    fn store_resolved_gl_texture(id: egui::TextureId, texture: glow::Texture) {
        RESOLVED_GL_TEXTURE.with(|slot| {
            *slot.borrow_mut() = Some((id, texture));
        });
    }

    fn lookup_resolved_gl_texture(id: egui::TextureId) -> Option<glow::Texture> {
        RESOLVED_GL_TEXTURE.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|(cached_id, tex)| (*cached_id == id).then_some(*tex))
        })
    }

    fn clear_resolved_gl_texture() {
        RESOLVED_GL_TEXTURE.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }

    struct VideoInner {
        bus: EventBus,
        devices: Vec<VideoDeviceEntry>,
        active_device_index: Option<u32>,
        active_group_id: Option<String>,
        active_mode: Option<VideoMode>,
        capabilities: Option<CapabilityRange>,
        stream: Option<MediaStream>,
        video_el: Option<HtmlVideoElement>,
        /// Managed `egui::TextureHandle` keeps the underlying GL texture alive until dropped.
        texture_handle: Option<egui::TextureHandle>,
        gl_texture: Option<glow::Texture>,
        frame_dirty: bool,
        frame_width: u32,
        frame_height: u32,
        sequence: u64,
        last_video_time: f64,
        generation: u64,
        on_device_change: Option<Closure<dyn FnMut()>>,
        on_frame_cb: Option<Closure<dyn FnMut(JsValue, JsValue)>>,
        on_raf_cb: Option<Closure<dyn FnMut(f64)>>,
        on_device_change_notify: Option<Box<dyn Fn()>>,
    }

    #[derive(Clone)]
    pub struct WebVideoService {
        inner: Rc<RefCell<VideoInner>>,
    }

    impl WebVideoService {
        pub fn new(bus: EventBus) -> Self {
            let service = Self {
                inner: Rc::new(RefCell::new(VideoInner {
                    bus,
                    devices: Vec::new(),
                    active_device_index: None,
                    active_group_id: None,
                    active_mode: None,
                    capabilities: None,
                    stream: None,
                    video_el: None,
                    texture_handle: None,
                    gl_texture: None,
                    frame_dirty: false,
                    frame_width: 0,
                    frame_height: 0,
                    sequence: 0,
                    last_video_time: -1.0,
                    generation: 0,
                    on_device_change: None,
                    on_frame_cb: None,
                    on_raf_cb: None,
                    on_device_change_notify: None,
                })),
            };
            service.install_device_change_listener();
            service
        }

        /// Register an extra callback (e.g. refresh audio devices on USB hot-plug).
        pub fn set_device_change_hook(&self, hook: impl Fn() + 'static) {
            self.inner.borrow_mut().on_device_change_notify = Some(Box::new(hook));
        }

        /// Group ID of the currently active video capture card (for automatic audio pairing).
        pub fn active_group_id(&self) -> Option<String> {
            self.inner.borrow().active_group_id.clone()
        }

        /// Active `<video>` element, used by `screenshot.rs` to export a single PNG frame.
        pub fn active_video_element(&self) -> Option<HtmlVideoElement> {
            self.inner.borrow().video_el.clone()
        }

        /// Active `getUserMedia` video `MediaStream`, used by `recorder.rs` for zero-copy MediaRecorder.
        pub fn active_stream(&self) -> Option<MediaStream> {
            self.inner.borrow().stream.clone()
        }

        /// Current video frame dimensions `(width, height)`, if a frame has been received.
        pub fn active_resolution(&self) -> Option<(u32, u32)> {
            let inner = self.inner.borrow();
            if inner.frame_width > 0 && inner.frame_height > 0 {
                Some((inner.frame_width, inner.frame_height))
            } else {
                None
            }
        }

        fn install_device_change_listener(&self) {
            let Some(media_devices) = get_media_devices() else {
                log::warn!("navigator.mediaDevices is unavailable; skipping devicechange listener");
                return;
            };
            let weak = Rc::downgrade(&self.inner);
            let cb = Closure::wrap(Box::new(move || {
                let Some(rc) = weak.upgrade() else {
                    return;
                };
                let svc = WebVideoService { inner: rc };
                svc.refresh_devices(false);
                if let Some(hook) = svc.inner.borrow().on_device_change_notify.as_ref() {
                    hook();
                };
            }) as Box<dyn FnMut()>);
            match media_devices.add_event_listener_with_callback(
                "devicechange",
                cb.as_ref().unchecked_ref::<Function>(),
            ) {
                Ok(()) => {
                    self.inner.borrow_mut().on_device_change = Some(cb);
                }
                Err(err) => {
                    log::warn!(
                        "{}",
                        format_js_error(
                            "failed to register mediaDevices devicechange listener",
                            &err
                        )
                    );
                }
            }
        }

        /// Enumerate `videoinput` devices. When `request_permission_if_blank` is true and labels
        /// are empty (browser hides device labels before permission), briefly requests video access.
        pub fn refresh_devices(&self, request_permission_if_blank: bool) {
            let Some(media_devices) = get_media_devices() else {
                self.inner.borrow().bus.push(PlatformEvent::VideoChanged {
                    state: LinkState::Failed(
                        "navigator.mediaDevices is unavailable (HTTPS/localhost required and media access must not be blocked by browser extensions or policy)"
                            .to_string(),
                    ),
                    info: None,
                });
                return;
            };
            let this = self.clone();
            spawn_local(async move {
                let mut entries = match enumerate_video_inputs(&media_devices).await {
                    Ok(list) => list,
                    Err(err) => {
                        log::warn!("enumerateDevices failed: {err}");
                        return;
                    }
                };
                let all_blank = !entries.is_empty()
                    && entries
                        .iter()
                        .all(|e| e.name.starts_with("Capture Device #"));
                if request_permission_if_blank && all_blank {
                    // Request temporary video permission so labels & deviceIds become populated.
                    let constraints = MediaStreamConstraints::new();
                    constraints.set_video(&JsValue::TRUE);
                    constraints.set_audio(&JsValue::FALSE);
                    if let Ok(promise) = media_devices.get_user_media_with_constraints(&constraints)
                    {
                        if let Ok(stream_val) = JsFuture::from(promise).await {
                            if let Ok(stream) = stream_val.dyn_into::<MediaStream>() {
                                stop_media_stream(&stream);
                            }
                            if let Ok(updated) = enumerate_video_inputs(&media_devices).await {
                                entries = updated;
                            }
                        }
                    }
                }
                let ui_list: Vec<VideoDevice> =
                    entries.iter().map(VideoDeviceEntry::to_ui).collect();
                {
                    let mut inner = this.inner.borrow_mut();
                    inner.devices = entries;
                    inner.bus.push(PlatformEvent::VideoDevices(ui_list));
                }
            });
        }

        pub fn list_modes(&self, device_index: u32, device_name: String) {
            let inner = self.inner.borrow();
            let (caps, active) = if inner.active_device_index == Some(device_index) {
                (inner.capabilities, inner.active_mode)
            } else {
                (None, None)
            };
            let modes = modes_from_capabilities(caps, active);
            inner.bus.push(PlatformEvent::VideoModes {
                device_index,
                device_name,
                modes,
            });
        }

        pub fn connect(&self, device: VideoDevice, requested: VideoMode) {
            let Some(media_devices) = get_media_devices() else {
                self.inner.borrow().bus.push(PlatformEvent::VideoChanged {
                    state: LinkState::Failed(
                        "navigator.mediaDevices is unavailable (HTTPS/localhost required and media access must not be blocked by browser extensions or policy)"
                            .to_string(),
                    ),
                    info: None,
                });
                return;
            };

            self.stop_stream_only();

            let (entry, generation) = {
                let mut inner = self.inner.borrow_mut();
                inner.generation = inner.generation.wrapping_add(1);
                let found = inner
                    .devices
                    .iter()
                    .find(|d| d.index == device.index && d.name == device.name)
                    .or_else(|| inner.devices.iter().find(|d| d.index == device.index))
                    .or_else(|| inner.devices.iter().find(|d| d.name == device.name))
                    .cloned();
                (found, inner.generation)
            };

            let this = self.clone();
            spawn_local(async move {
                let constraints = build_video_constraints(
                    entry.as_ref().map(|e| e.device_id.as_str()),
                    requested,
                );
                let promise = match media_devices.get_user_media_with_constraints(&constraints) {
                    Ok(p) => p,
                    Err(err) => {
                        this.fail_video(generation, format_js_error("getUserMedia failed", &err));
                        return;
                    }
                };
                let stream_val = match JsFuture::from(promise).await {
                    Ok(v) => v,
                    Err(err) => {
                        this.fail_video(
                            generation,
                            format_js_error("Failed to open capture device", &err),
                        );
                        return;
                    }
                };
                let Ok(stream) = stream_val.dyn_into::<MediaStream>() else {
                    this.fail_video(generation, "Unexpected getUserMedia response".to_string());
                    return;
                };

                // Stale connect superseded by disconnect or another connect.
                if this.inner.borrow().generation != generation {
                    stop_media_stream(&stream);
                    return;
                }

                // Refresh device labels now that permission is granted.
                if let Ok(updated) = enumerate_video_inputs(&media_devices).await {
                    let ui_list: Vec<VideoDevice> =
                        updated.iter().map(VideoDeviceEntry::to_ui).collect();
                    let mut inner = this.inner.borrow_mut();
                    inner.devices = updated;
                    inner.bus.push(PlatformEvent::VideoDevices(ui_list));
                }

                let video_tracks = stream.get_video_tracks();
                let track = video_tracks.get(0).dyn_into::<MediaStreamTrack>().ok();

                let (actual_mode, caps, actual_name, group_id) = match track.as_ref() {
                    Some(t) => {
                        let settings = extract_track_settings(t);
                        let caps = extract_track_capabilities(t);
                        let label = t.label();
                        let name = if label.is_empty() {
                            device.name.clone()
                        } else {
                            label
                        };
                        let gid = extract_track_group_id(t)
                            .or_else(|| entry.as_ref().map(|e| e.group_id.clone()))
                            .filter(|g| !g.is_empty());
                        (settings, caps, name, gid)
                    }
                    None => (
                        VideoMode::new(requested.width, requested.height, requested.fps),
                        None,
                        device.name.clone(),
                        entry.as_ref().map(|e| e.group_id.clone()),
                    ),
                };

                let video_el = match create_hidden_video(&stream) {
                    Ok(v) => v,
                    Err(msg) => {
                        stop_media_stream(&stream);
                        this.fail_video(generation, msg);
                        return;
                    }
                };

                if let Ok(play_promise) = video_el.play() {
                    let _ = JsFuture::from(play_promise).await;
                }

                if this.inner.borrow().generation != generation {
                    stop_media_stream(&stream);
                    video_el.set_src_object(None);
                    return;
                }

                let width = video_el.video_width().max(actual_mode.width);
                let height = video_el.video_height().max(actual_mode.height);
                let reported_mode = VideoMode::new(width.max(1), height.max(1), actual_mode.fps);

                {
                    let mut inner = this.inner.borrow_mut();
                    inner.stream = Some(stream);
                    inner.video_el = Some(video_el.clone());
                    inner.active_device_index = Some(device.index);
                    inner.active_group_id = group_id;
                    inner.active_mode = Some(reported_mode);
                    inner.capabilities = caps;
                    inner.frame_width = reported_mode.width;
                    inner.frame_height = reported_mode.height;
                    inner.frame_dirty = true;
                    inner.sequence = 1;
                    inner.last_video_time = -1.0;

                    let info = VideoInfo {
                        device: actual_name.clone(),
                        actual: reported_mode,
                        format: "UVC (WebGL2)".to_string(),
                    };
                    inner.bus.push(PlatformEvent::VideoChanged {
                        state: LinkState::Ready,
                        info: Some(info),
                    });
                    let modes = modes_from_capabilities(caps, Some(reported_mode));
                    inner.bus.push(PlatformEvent::VideoModes {
                        device_index: device.index,
                        device_name: actual_name,
                        modes,
                    });
                }

                this.start_frame_loop(generation, video_el);
            });
        }

        pub fn disconnect(&self) {
            self.stop_stream_only();
            let mut inner = self.inner.borrow_mut();
            inner.generation = inner.generation.wrapping_add(1);
            inner.bus.push(PlatformEvent::VideoChanged {
                state: LinkState::Disconnected,
                info: None,
            });
        }

        pub fn shutdown(&self) {
            self.stop_stream_only();
            let mut inner = self.inner.borrow_mut();
            inner.generation = inner.generation.wrapping_add(1);
            if let Some(cb) = inner.on_device_change.take() {
                if let Some(md) = get_media_devices() {
                    let _ = md.remove_event_listener_with_callback(
                        "devicechange",
                        cb.as_ref().unchecked_ref(),
                    );
                }
            }
        }

        fn stop_stream_only(&self) {
            let mut inner = self.inner.borrow_mut();
            if let Some(video) = inner.video_el.take() {
                video.pause().ok();
                video.set_src_object(None);
                video.remove();
            }
            if let Some(stream) = inner.stream.take() {
                stop_media_stream(&stream);
            }
            inner.texture_handle = None;
            inner.gl_texture = None;
            clear_resolved_gl_texture();
            inner.active_device_index = None;
            inner.active_group_id = None;
            inner.active_mode = None;
            inner.capabilities = None;
            inner.frame_dirty = false;
            inner.frame_width = 0;
            inner.frame_height = 0;
            inner.on_frame_cb = None;
            inner.on_raf_cb = None;
        }

        fn fail_video(&self, generation: u64, message: String) {
            let inner = self.inner.borrow();
            if inner.generation != generation {
                return;
            }
            log::warn!("WebVideo error: {message}");
            inner.bus.push(PlatformEvent::VideoChanged {
                state: LinkState::Failed(message),
                info: None,
            });
        }

        fn start_frame_loop(&self, generation: u64, video: HtmlVideoElement) {
            let has_rvfc = Reflect::get(&video, &JsValue::from_str("requestVideoFrameCallback"))
                .ok()
                .and_then(|v| v.dyn_into::<Function>().ok())
                .is_some();

            if has_rvfc {
                self.schedule_rvfc(generation, video);
            } else {
                self.schedule_raf_fallback(generation, video);
            }
        }

        fn schedule_rvfc(&self, generation: u64, video: HtmlVideoElement) {
            let this = self.clone();
            let video_for_cb = video.clone();
            let cb = Closure::wrap(Box::new(move |_now: JsValue, _meta: JsValue| {
                let keep_going = {
                    let mut inner = this.inner.borrow_mut();
                    if inner.generation != generation {
                        false
                    } else {
                        if !is_document_hidden() && video_for_cb.ready_state() >= 2 {
                            let w = video_for_cb.video_width();
                            let h = video_for_cb.video_height();
                            if w > 0 && h > 0 {
                                inner.frame_width = w;
                                inner.frame_height = h;
                                inner.frame_dirty = true;
                                inner.sequence = inner.sequence.saturating_add(1);
                                inner.bus.wake();
                            }
                        }
                        true
                    }
                };
                if keep_going {
                    this.schedule_rvfc(generation, video_for_cb.clone());
                }
            }) as Box<dyn FnMut(JsValue, JsValue)>);

            if let Ok(rvfc) = Reflect::get(&video, &JsValue::from_str("requestVideoFrameCallback"))
            {
                if let Ok(func) = rvfc.dyn_into::<Function>() {
                    let _ = func.call1(&video, cb.as_ref().unchecked_ref());
                }
            }
            self.inner.borrow_mut().on_frame_cb = Some(cb);
        }

        fn schedule_raf_fallback(&self, generation: u64, video: HtmlVideoElement) {
            let Some(window) = web_sys::window() else {
                return;
            };
            let this = self.clone();
            let video_for_cb = video.clone();
            let cb = Closure::wrap(Box::new(move |_ts: f64| {
                let keep_going = {
                    let mut inner = this.inner.borrow_mut();
                    if inner.generation != generation {
                        false
                    } else {
                        if !is_document_hidden() && video_for_cb.ready_state() >= 2 {
                            let t = video_for_cb.current_time();
                            if (t - inner.last_video_time).abs() > f64::EPSILON {
                                inner.last_video_time = t;
                                let w = video_for_cb.video_width();
                                let h = video_for_cb.video_height();
                                if w > 0 && h > 0 {
                                    inner.frame_width = w;
                                    inner.frame_height = h;
                                    inner.frame_dirty = true;
                                    inner.sequence = inner.sequence.saturating_add(1);
                                    inner.bus.wake();
                                }
                            }
                        }
                        true
                    }
                };
                if keep_going {
                    this.schedule_raf_fallback(generation, video_for_cb.clone());
                }
            }) as Box<dyn FnMut(f64)>);

            let _ = window.request_animation_frame(cb.as_ref().unchecked_ref());
            self.inner.borrow_mut().on_raf_cb = Some(cb);
        }

        /// Called once per frame in `WebApp::ui` before `KvmApp::ui`.
        ///
        /// On the first frame after a stream opens, allocates a managed 1×1 `TextureHandle` and
        /// registers a one-shot `egui_glow::CallbackFn` to discover its backing `glow::Texture`.
        /// On every subsequent dirty frame, uploads `<video>` directly to that GPU texture via
        /// WebGL2 `tex_image_2d_with_html_video` with zero WASM memory copy.
        pub fn upload_frame_to_gpu(&self, ui: &mut egui::Ui, gl: Option<&Arc<glow::Context>>) {
            let mut inner = self.inner.borrow_mut();
            let Some(video) = inner.video_el.clone() else {
                return;
            };
            if is_document_hidden() || video.ready_state() < 2 {
                return;
            }
            let w = video.video_width();
            let h = video.video_height();
            if w == 0 || h == 0 {
                return;
            }
            inner.frame_width = w;
            inner.frame_height = h;

            let tex_id = match inner.texture_handle.as_ref() {
                Some(handle) => handle.id(),
                None => {
                    let placeholder = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
                    let handle = ui.ctx().load_texture(
                        "kvm-web-video",
                        placeholder,
                        egui::TextureOptions::LINEAR,
                    );
                    let id = handle.id();
                    inner.texture_handle = Some(handle);
                    id
                }
            };

            if inner.gl_texture.is_none() {
                if let Some(resolved) = lookup_resolved_gl_texture(tex_id) {
                    inner.gl_texture = Some(resolved);
                } else {
                    // Discover the backing `glow::Texture` from `egui_glow::Painter` during this
                    // frame's paint pass, then trigger an immediate repaint to upload frame 1.
                    let ctx = ui.ctx().clone();
                    let callback = eframe::egui_glow::CallbackFn::new(move |_info, painter| {
                        if let Some(gl_tex) = painter.texture(tex_id) {
                            store_resolved_gl_texture(tex_id, gl_tex);
                            ctx.request_repaint();
                        }
                    });
                    ui.painter().add(egui::PaintCallback {
                        rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(1.0)),
                        callback: Arc::new(callback),
                    });
                    return;
                }
            }

            if !inner.frame_dirty {
                return;
            }

            let Some(gl) = gl else {
                return;
            };
            let Some(gl_tex) = inner.gl_texture else {
                return;
            };

            // SAFETY: `gl` is the live WebGL2 context owned by `eframe`, `gl_tex` belongs to this
            // context (managed by `inner.texture_handle`), and `video` has `readyState >= 2`.
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(gl_tex));
                // Keep egui's top-left UV convention and prevent WebGL state leakage.
                gl.pixel_store_i32(UNPACK_FLIP_Y_WEBGL, 0);
                gl.pixel_store_i32(UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MIN_FILTER,
                    glow::LINEAR as i32,
                );
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MAG_FILTER,
                    glow::LINEAR as i32,
                );
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_S,
                    glow::CLAMP_TO_EDGE as i32,
                );
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_T,
                    glow::CLAMP_TO_EDGE as i32,
                );
                gl.tex_image_2d_with_html_video(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    &video,
                );
                gl.pixel_store_i32(UNPACK_FLIP_Y_WEBGL, 0);
                gl.pixel_store_i32(UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            inner.frame_dirty = false;
        }

        /// Returns the latest external GPU frame metadata for `kvm-ui::draw_video`.
        pub fn current_external_frame(&self) -> Option<ExternalVideoFrame> {
            let inner = self.inner.borrow();
            let handle = inner.texture_handle.as_ref()?;
            if inner.gl_texture.is_none() || inner.frame_width == 0 || inner.frame_height == 0 {
                return None;
            }
            Some(ExternalVideoFrame {
                texture_id: handle.id(),
                width: inner.frame_width,
                height: inner.frame_height,
                sequence: inner.sequence,
            })
        }
    }

    pub(crate) fn get_media_devices() -> Option<web_sys::MediaDevices> {
        let window = web_sys::window()?;
        // `Navigator::media_devices()` only returns `Err` if the JS getter throws; when
        // `navigator.mediaDevices` is `null` or `undefined` (e.g. blocked by a privacy/WebRTC
        // extension, policy, or insecure context), `web-sys` still yields `Ok(null/undefined)`.
        let md = window.navigator().media_devices().ok()?;
        let val: &JsValue = md.as_ref();
        if val.is_null() || val.is_undefined() || !val.is_object() {
            return None;
        }
        Some(md)
    }

    fn is_document_hidden() -> bool {
        web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.visibility_state() == VisibilityState::Hidden)
    }

    async fn enumerate_video_inputs(
        media_devices: &web_sys::MediaDevices,
    ) -> Result<Vec<VideoDeviceEntry>, String> {
        let promise = media_devices
            .enumerate_devices()
            .map_err(|err| format_js_error("enumerateDevices failed", &err))?;
        let val = JsFuture::from(promise)
            .await
            .map_err(|err| format_js_error("enumerateDevices rejected", &err))?;
        let arr = Array::from(&val);
        let mut entries = Vec::new();
        let mut index = 0u32;
        for item in arr.iter() {
            let Ok(info) = item.dyn_into::<MediaDeviceInfo>() else {
                continue;
            };
            if info.kind() != MediaDeviceKind::Videoinput {
                continue;
            }
            let raw_label = info.label();
            let name = if raw_label.trim().is_empty() {
                format!("Capture Device #{}", index + 1)
            } else {
                raw_label
            };
            entries.push(VideoDeviceEntry {
                index,
                device_id: info.device_id(),
                group_id: info.group_id(),
                name,
            });
            index += 1;
        }
        Ok(entries)
    }

    fn build_video_constraints(
        device_id: Option<&str>,
        requested: VideoMode,
    ) -> MediaStreamConstraints {
        let video_obj = Object::new();
        if let Some(id) = device_id.filter(|s| !s.is_empty()) {
            let exact = Object::new();
            let _ = Reflect::set(&exact, &JsValue::from_str("exact"), &JsValue::from_str(id));
            let _ = Reflect::set(&video_obj, &JsValue::from_str("deviceId"), &exact);
        }
        if requested.width > 0 && requested.height > 0 {
            let w = Object::new();
            let _ = Reflect::set(
                &w,
                &JsValue::from_str("ideal"),
                &JsValue::from_f64(f64::from(requested.width)),
            );
            let h = Object::new();
            let _ = Reflect::set(
                &h,
                &JsValue::from_str("ideal"),
                &JsValue::from_f64(f64::from(requested.height)),
            );
            let _ = Reflect::set(&video_obj, &JsValue::from_str("width"), &w);
            let _ = Reflect::set(&video_obj, &JsValue::from_str("height"), &h);
        } else {
            // Highest available: bias toward 1080p60 on standard HDMI capture cards.
            let w = Object::new();
            let _ = Reflect::set(&w, &JsValue::from_str("ideal"), &JsValue::from_f64(1920.0));
            let h = Object::new();
            let _ = Reflect::set(&h, &JsValue::from_str("ideal"), &JsValue::from_f64(1080.0));
            let _ = Reflect::set(&video_obj, &JsValue::from_str("width"), &w);
            let _ = Reflect::set(&video_obj, &JsValue::from_str("height"), &h);
        }
        if requested.fps > 0 {
            let fps = Object::new();
            let _ = Reflect::set(
                &fps,
                &JsValue::from_str("ideal"),
                &JsValue::from_f64(f64::from(requested.fps)),
            );
            let _ = Reflect::set(&video_obj, &JsValue::from_str("frameRate"), &fps);
        } else {
            let fps = Object::new();
            let _ = Reflect::set(&fps, &JsValue::from_str("ideal"), &JsValue::from_f64(60.0));
            let _ = Reflect::set(&video_obj, &JsValue::from_str("frameRate"), &fps);
        }

        let constraints = MediaStreamConstraints::new();
        constraints.set_video(&video_obj);
        constraints.set_audio(&JsValue::FALSE);
        constraints
    }

    fn create_hidden_video(stream: &MediaStream) -> Result<HtmlVideoElement, String> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or_else(|| "missing DOM document".to_string())?;
        let el = document
            .create_element("video")
            .map_err(|err| format_js_error("createElement(video) failed", &err))?
            .dyn_into::<HtmlVideoElement>()
            .map_err(|_| "element is not HtmlVideoElement".to_string())?;
        el.set_autoplay(true);
        el.set_muted(true);
        let _ = el.set_attribute("playsinline", "");
        let _ = el.style().set_property("display", "none");
        el.set_src_object(Some(stream));
        if let Some(body) = document.body() {
            let _ = body.append_child(&el);
        }
        Ok(el)
    }

    fn stop_media_stream(stream: &MediaStream) {
        let tracks = stream.get_tracks();
        for item in tracks.iter() {
            if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                track.stop();
            }
        }
    }

    fn extract_track_settings(track: &MediaStreamTrack) -> VideoMode {
        let settings = js_call_0(track.as_ref(), "getSettings");
        let w = js_get_u32(&settings, "width").unwrap_or(0);
        let h = js_get_u32(&settings, "height").unwrap_or(0);
        let fps = js_get_u32(&settings, "frameRate").unwrap_or(0);
        VideoMode::new(w, h, fps)
    }

    fn extract_track_group_id(track: &MediaStreamTrack) -> Option<String> {
        let settings = js_call_0(track.as_ref(), "getSettings");
        Reflect::get(&settings, &JsValue::from_str("groupId"))
            .ok()
            .and_then(|v| v.as_string())
    }

    fn extract_track_capabilities(track: &MediaStreamTrack) -> Option<CapabilityRange> {
        let caps = js_call_0(track.as_ref(), "getCapabilities");
        if caps.is_undefined() || caps.is_null() {
            return None;
        }
        let width_obj = Reflect::get(&caps, &JsValue::from_str("width")).ok()?;
        let height_obj = Reflect::get(&caps, &JsValue::from_str("height")).ok()?;
        let fps_obj = Reflect::get(&caps, &JsValue::from_str("frameRate")).ok();

        let min_width = js_get_u32(&width_obj, "min").unwrap_or(640);
        let max_width = js_get_u32(&width_obj, "max").unwrap_or(1920);
        let min_height = js_get_u32(&height_obj, "min").unwrap_or(480);
        let max_height = js_get_u32(&height_obj, "max").unwrap_or(1080);
        let min_fps = fps_obj
            .as_ref()
            .and_then(|o| js_get_u32(o, "min"))
            .unwrap_or(15);
        let max_fps = fps_obj
            .as_ref()
            .and_then(|o| js_get_u32(o, "max"))
            .unwrap_or(60);

        Some(CapabilityRange {
            min_width,
            max_width,
            min_height,
            max_height,
            min_fps,
            max_fps,
        })
    }

    fn js_call_0(target: &JsValue, method: &str) -> JsValue {
        Reflect::get(target, &JsValue::from_str(method))
            .ok()
            .and_then(|v| v.dyn_into::<Function>().ok())
            .and_then(|f| f.call0(target).ok())
            .unwrap_or(JsValue::UNDEFINED)
    }

    fn js_get_u32(obj: &JsValue, key: &str) -> Option<u32> {
        let val = Reflect::get(obj, &JsValue::from_str(key)).ok()?;
        let num = val.as_f64()?;
        if num.is_finite() && num >= 0.0 {
            Some(num.round() as u32)
        } else {
            None
        }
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
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web::get_media_devices;
#[cfg(target_arch = "wasm32")]
pub use web::WebVideoService;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_ladder_intersects_bounds_and_sorts_largest_first() {
        let range = CapabilityRange {
            min_width: 640,
            max_width: 1920,
            min_height: 480,
            max_height: 1080,
            min_fps: 25,
            max_fps: 60,
        };
        let modes = modes_from_capabilities(Some(range), None);
        assert_eq!(modes.first(), Some(&VideoMode::new(1920, 1080, 60)));
        assert!(modes.iter().all(|m| m.width <= 1920 && m.height <= 1080));
        assert!(modes.iter().all(|m| m.fps >= 25 && m.fps <= 60));
        assert!(modes.contains(&VideoMode::new(1280, 720, 30)));
        assert!(!modes.contains(&VideoMode::new(3840, 2160, 60)));
        assert!(!modes.contains(&VideoMode::new(1920, 1080, 15)));
    }

    #[test]
    fn active_non_standard_mode_is_preserved_and_deduplicated() {
        let active = VideoMode::new(1440, 900, 60);
        let modes = modes_from_capabilities(None, Some(active));
        assert!(modes.contains(&active));
        let count = modes.iter().filter(|m| **m == active).count();
        assert_eq!(count, 1);
    }
}
