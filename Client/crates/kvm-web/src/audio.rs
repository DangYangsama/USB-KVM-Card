//! USB HDMI capture card audio monitoring (`audioinput` -> Web Audio `GainNode` -> speakers).
//!
//! Default state is muted/stopped. When enabled, disables browser voice processing
//! (`echoCancellation`, `noiseSuppression`, `autoGainControl`) so HDMI audio stays faithful,
//! and stops all tracks cleanly when muted or disconnected.

use kvm_ui::AudioDevice;

/// Browser audio input device entry mapping UI `index: u32` to Web `deviceId` and USB `groupId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceEntry {
    pub index: u32,
    pub device_id: String,
    pub group_id: String,
    pub name: String,
}

impl AudioDeviceEntry {
    pub fn to_ui(&self) -> AudioDevice {
        AudioDevice::new(self.index, self.name.clone())
    }
}

/// Keywords commonly used by USB HDMI capture cards (MS2109 / MacroSilicon / UVC capture dongles).
const CAPTURE_AUDIO_HINTS: &[&str] = &[
    "ms2109",
    "usb digital audio",
    "digital audio interface",
    "hdmi",
    "capture",
    "macrosilicon",
    "usb audio",
];

/// Selects the best audio input device:
/// 1. Explicit user-selected `preferred_index` if still present;
/// 2. Device sharing the same USB `groupId` as the active video capture card;
/// 3. Heuristic match on capture card audio names (`USB Digital Audio`, `MS2109`, `HDMI`, etc.);
/// 4. First available non-default audio input device (or first device overall).
pub fn choose_audio_device<'a>(
    devices: &'a [AudioDeviceEntry],
    preferred_index: Option<u32>,
    active_video_group_id: Option<&str>,
) -> Option<&'a AudioDeviceEntry> {
    if let Some(index) = preferred_index {
        if let Some(found) = devices.iter().find(|d| d.index == index) {
            return Some(found);
        }
    }
    if let Some(group_id) = active_video_group_id.filter(|g| !g.is_empty()) {
        if let Some(found) = devices.iter().find(|d| d.group_id == group_id) {
            return Some(found);
        }
    }
    if let Some(found) = devices.iter().find(|d| {
        let lower = d.name.to_ascii_lowercase();
        CAPTURE_AUDIO_HINTS.iter().any(|hint| lower.contains(hint))
    }) {
        return Some(found);
    }
    devices
        .iter()
        .find(|d| d.device_id != "default" && d.device_id != "communications")
        .or_else(|| devices.first())
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use js_sys::{Array, Object, Reflect};
    use kvm_ui::{AudioDevice, PlatformEvent};
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{
        AudioContext, AudioContextState, GainNode, MediaDeviceInfo, MediaDeviceKind, MediaStream,
        MediaStreamAudioSourceNode, MediaStreamConstraints, MediaStreamTrack,
    };

    use super::{choose_audio_device, AudioDeviceEntry};
    use crate::bus::EventBus;
    use crate::video::get_media_devices;

    struct AudioInner {
        bus: EventBus,
        devices: Vec<AudioDeviceEntry>,
        active_device_id: Option<String>,
        active_device_name: Option<String>,
        stream: Option<MediaStream>,
        audio_ctx: Option<AudioContext>,
        source: Option<MediaStreamAudioSourceNode>,
        gain: Option<GainNode>,
        generation: u64,
    }

    #[derive(Clone)]
    pub struct WebAudioService {
        inner: Rc<RefCell<AudioInner>>,
    }

    impl WebAudioService {
        pub fn new(bus: EventBus) -> Self {
            Self {
                inner: Rc::new(RefCell::new(AudioInner {
                    bus,
                    devices: Vec::new(),
                    active_device_id: None,
                    active_device_name: None,
                    stream: None,
                    audio_ctx: None,
                    source: None,
                    gain: None,
                    generation: 0,
                })),
            }
        }

        pub fn refresh_devices(&self) {
            let Some(media_devices) = get_media_devices() else {
                return;
            };
            let this = self.clone();
            spawn_local(async move {
                if let Ok(entries) = enumerate_audio_inputs(&media_devices).await {
                    let ui_list: Vec<AudioDevice> =
                        entries.iter().map(AudioDeviceEntry::to_ui).collect();
                    let mut inner = this.inner.borrow_mut();
                    inner.devices = entries;
                    inner.bus.push(PlatformEvent::AudioDevices(ui_list));
                }
            });
        }

        pub fn set_monitor(
            &self,
            enabled: bool,
            device_index: Option<u32>,
            volume: f32,
            active_video_group_id: Option<String>,
        ) {
            let volume = volume.clamp(0.0, 1.0);
            if !enabled {
                self.stop_monitoring(true);
                return;
            }

            // Fast path: already monitoring the exact same device -> just update gain smoothly.
            {
                let inner = self.inner.borrow();
                if let (Some(gain), Some(active_id)) =
                    (inner.gain.as_ref(), inner.active_device_id.as_deref())
                {
                    let desired = choose_audio_device(
                        &inner.devices,
                        device_index,
                        active_video_group_id.as_deref(),
                    );
                    if desired.is_none_or(|d| d.device_id == active_id) {
                        gain.gain().set_value(volume);
                        if let Some(ctx) = inner.audio_ctx.as_ref() {
                            if ctx.state() == AudioContextState::Suspended {
                                let _ = ctx.resume();
                            }
                        }
                        return;
                    }
                }
            }

            let Some(media_devices) = get_media_devices() else {
                self.inner.borrow().bus.push(PlatformEvent::AudioChanged {
                    active: false,
                    device: None,
                    error: Some(
                        "navigator.mediaDevices is unavailable (HTTPS/localhost required and media access must not be blocked by browser extensions or policy)"
                            .to_string(),
                    ),
                });
                return;
            };

            self.stop_monitoring(false);

            let generation = {
                let mut inner = self.inner.borrow_mut();
                inner.generation = inner.generation.wrapping_add(1);
                inner.generation
            };

            // Create AudioContext synchronously while still inside user activation so autoplay
            // policies allow immediate playback.
            let audio_ctx = match AudioContext::new() {
                Ok(ctx) => ctx,
                Err(err) => {
                    self.inner.borrow().bus.push(PlatformEvent::AudioChanged {
                        active: false,
                        device: None,
                        error: Some(format_js_error("AudioContext creation failed", &err)),
                    });
                    return;
                }
            };

            let this = self.clone();
            spawn_local(async move {
                // Re-enumerate before selecting so hot-plugged USB capture audio appears.
                if let Ok(entries) = enumerate_audio_inputs(&media_devices).await {
                    let ui_list: Vec<AudioDevice> =
                        entries.iter().map(AudioDeviceEntry::to_ui).collect();
                    let mut inner = this.inner.borrow_mut();
                    inner.devices = entries;
                    inner.bus.push(PlatformEvent::AudioDevices(ui_list));
                }

                let chosen = {
                    let inner = this.inner.borrow();
                    choose_audio_device(
                        &inner.devices,
                        device_index,
                        active_video_group_id.as_deref(),
                    )
                    .cloned()
                };

                let constraints =
                    build_audio_constraints(chosen.as_ref().map(|d| d.device_id.as_str()));
                let promise = match media_devices.get_user_media_with_constraints(&constraints) {
                    Ok(p) => p,
                    Err(err) => {
                        let _ = audio_ctx.close();
                        this.report_error(
                            generation,
                            format_js_error("Audio getUserMedia failed", &err),
                        );
                        return;
                    }
                };
                let stream_val = match JsFuture::from(promise).await {
                    Ok(v) => v,
                    Err(err) => {
                        let _ = audio_ctx.close();
                        this.report_error(
                            generation,
                            format_js_error("Capture audio permission or open failed", &err),
                        );
                        return;
                    }
                };
                let Ok(stream) = stream_val.dyn_into::<MediaStream>() else {
                    let _ = audio_ctx.close();
                    this.report_error(generation, "Unexpected audio MediaStream".to_string());
                    return;
                };

                if this.inner.borrow().generation != generation {
                    stop_media_stream(&stream);
                    let _ = audio_ctx.close();
                    return;
                }

                // Refresh device labels now that audio permission has been granted.
                if let Ok(updated) = enumerate_audio_inputs(&media_devices).await {
                    let ui_list: Vec<AudioDevice> =
                        updated.iter().map(AudioDeviceEntry::to_ui).collect();
                    let mut inner = this.inner.borrow_mut();
                    inner.devices = updated;
                    inner.bus.push(PlatformEvent::AudioDevices(ui_list));
                }

                if audio_ctx.state() == AudioContextState::Suspended {
                    if let Ok(resume_promise) = audio_ctx.resume() {
                        let _ = JsFuture::from(resume_promise).await;
                    }
                }

                let source = match audio_ctx.create_media_stream_source(&stream) {
                    Ok(s) => s,
                    Err(err) => {
                        stop_media_stream(&stream);
                        let _ = audio_ctx.close();
                        this.report_error(
                            generation,
                            format_js_error("Failed to create audio source node", &err),
                        );
                        return;
                    }
                };
                let gain = match audio_ctx.create_gain() {
                    Ok(g) => g,
                    Err(err) => {
                        stop_media_stream(&stream);
                        let _ = audio_ctx.close();
                        this.report_error(
                            generation,
                            format_js_error("Failed to create audio gain node", &err),
                        );
                        return;
                    }
                };
                gain.gain().set_value(volume);
                if let Err(err) = source.connect_with_audio_node(&gain) {
                    stop_media_stream(&stream);
                    let _ = audio_ctx.close();
                    this.report_error(
                        generation,
                        format_js_error("Failed to connect audio graph", &err),
                    );
                    return;
                }
                if let Err(err) = gain.connect_with_audio_node(&audio_ctx.destination()) {
                    stop_media_stream(&stream);
                    let _ = audio_ctx.close();
                    this.report_error(
                        generation,
                        format_js_error("Failed to connect audio destination", &err),
                    );
                    return;
                }

                let track_label = stream
                    .get_audio_tracks()
                    .get(0)
                    .dyn_into::<MediaStreamTrack>()
                    .ok()
                    .map(|t| t.label())
                    .filter(|s| !s.trim().is_empty());
                let device_name = track_label
                    .or_else(|| chosen.as_ref().map(|d| d.name.clone()))
                    .unwrap_or_else(|| "Capture Audio".to_string());
                let active_id = chosen
                    .as_ref()
                    .map(|d| d.device_id.clone())
                    .unwrap_or_default();

                let mut inner = this.inner.borrow_mut();
                if inner.generation != generation {
                    stop_media_stream(&stream);
                    let _ = audio_ctx.close();
                    return;
                }
                inner.stream = Some(stream);
                inner.audio_ctx = Some(audio_ctx);
                inner.source = Some(source);
                inner.gain = Some(gain);
                inner.active_device_id = Some(active_id);
                inner.active_device_name = Some(device_name.clone());
                inner.bus.push(PlatformEvent::AudioChanged {
                    active: true,
                    device: Some(device_name),
                    error: None,
                });
            });
        }

        pub fn shutdown(&self) {
            self.stop_monitoring(false);
        }

        /// Returns audio tracks exclusively owned by the caller for recording.
        ///
        /// If audio monitoring is already active, clones the live track(s) so muting or
        /// unmuting local monitoring mid-recording never interrupts the recorder. Otherwise
        /// opens the preferred / paired capture audio input with raw stereo constraints.
        pub async fn acquire_recording_audio_tracks(
            &self,
            device_index: Option<u32>,
            active_video_group_id: Option<String>,
        ) -> Result<Vec<MediaStreamTrack>, String> {
            // Fast path: clone from already-active monitoring stream.
            if let Some(stream) = self.inner.borrow().stream.clone() {
                let mut cloned = Vec::new();
                for item in stream.get_audio_tracks().iter() {
                    if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                        cloned.push(track.clone());
                    }
                }
                if !cloned.is_empty() {
                    return Ok(cloned);
                }
            }

            let media_devices = get_media_devices().ok_or_else(|| {
                "navigator.mediaDevices is unavailable for capture audio".to_string()
            })?;

            if let Ok(entries) = enumerate_audio_inputs(&media_devices).await {
                let ui_list: Vec<AudioDevice> =
                    entries.iter().map(AudioDeviceEntry::to_ui).collect();
                let mut inner = self.inner.borrow_mut();
                inner.devices = entries;
                inner.bus.push(PlatformEvent::AudioDevices(ui_list));
            }

            let chosen = {
                let inner = self.inner.borrow();
                choose_audio_device(
                    &inner.devices,
                    device_index,
                    active_video_group_id.as_deref(),
                )
                .cloned()
            };

            let constraints =
                build_audio_constraints(chosen.as_ref().map(|d| d.device_id.as_str()));
            let promise = media_devices
                .get_user_media_with_constraints(&constraints)
                .map_err(|err| format_js_error("Audio getUserMedia failed", &err))?;
            let stream_val = JsFuture::from(promise)
                .await
                .map_err(|err| format_js_error("Capture audio permission or open failed", &err))?;
            let stream = stream_val
                .dyn_into::<MediaStream>()
                .map_err(|_| "Unexpected audio MediaStream".to_string())?;

            let mut tracks = Vec::new();
            for item in stream.get_audio_tracks().iter() {
                if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                    tracks.push(track);
                }
            }
            if tracks.is_empty() {
                stop_media_stream(&stream);
                return Err("Audio stream contained no audio track".to_string());
            }
            Ok(tracks)
        }

        fn stop_monitoring(&self, emit_event: bool) {
            let mut inner = self.inner.borrow_mut();
            inner.generation = inner.generation.wrapping_add(1);
            let was_active = inner.stream.is_some() || inner.audio_ctx.is_some();
            if let Some(source) = inner.source.take() {
                let _ = source.disconnect();
            }
            if let Some(gain) = inner.gain.take() {
                let _ = gain.disconnect();
            }
            if let Some(stream) = inner.stream.take() {
                stop_media_stream(&stream);
            }
            if let Some(ctx) = inner.audio_ctx.take() {
                let _ = ctx.close();
            }
            inner.active_device_id = None;
            inner.active_device_name = None;
            if emit_event && was_active {
                inner.bus.push(PlatformEvent::AudioChanged {
                    active: false,
                    device: None,
                    error: None,
                });
            }
        }

        fn report_error(&self, generation: u64, message: String) {
            let inner = self.inner.borrow();
            if inner.generation != generation {
                return;
            }
            log::warn!("WebAudio error: {message}");
            inner.bus.push(PlatformEvent::AudioChanged {
                active: false,
                device: None,
                error: Some(message),
            });
        }
    }

    async fn enumerate_audio_inputs(
        media_devices: &web_sys::MediaDevices,
    ) -> Result<Vec<AudioDeviceEntry>, String> {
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
            if info.kind() != MediaDeviceKind::Audioinput {
                continue;
            }
            let raw_label = info.label();
            let name = if raw_label.trim().is_empty() {
                format!("Audio Input #{}", index + 1)
            } else {
                raw_label
            };
            entries.push(AudioDeviceEntry {
                index,
                device_id: info.device_id(),
                group_id: info.group_id(),
                name,
            });
            index += 1;
        }
        Ok(entries)
    }

    /// Raw stereo passthrough: explicitly disable voice AEC / NS / AGC so HDMI sound is crisp.
    fn build_audio_constraints(device_id: Option<&str>) -> MediaStreamConstraints {
        let audio_obj = Object::new();
        if let Some(id) = device_id.filter(|s| !s.is_empty()) {
            let exact = Object::new();
            let _ = Reflect::set(&exact, &JsValue::from_str("exact"), &JsValue::from_str(id));
            let _ = Reflect::set(&audio_obj, &JsValue::from_str("deviceId"), &exact);
        }
        let _ = Reflect::set(
            &audio_obj,
            &JsValue::from_str("echoCancellation"),
            &JsValue::FALSE,
        );
        let _ = Reflect::set(
            &audio_obj,
            &JsValue::from_str("noiseSuppression"),
            &JsValue::FALSE,
        );
        let _ = Reflect::set(
            &audio_obj,
            &JsValue::from_str("autoGainControl"),
            &JsValue::FALSE,
        );
        let _ = Reflect::set(
            &audio_obj,
            &JsValue::from_str("channelCount"),
            &JsValue::from_f64(2.0),
        );

        let constraints = MediaStreamConstraints::new();
        constraints.set_audio(&audio_obj);
        constraints.set_video(&JsValue::FALSE);
        constraints
    }

    fn stop_media_stream(stream: &MediaStream) {
        let tracks = stream.get_tracks();
        for item in tracks.iter() {
            if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                track.stop();
            }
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
pub use web::WebAudioService;

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(index: u32, id: &str, group: &str, name: &str) -> AudioDeviceEntry {
        AudioDeviceEntry {
            index,
            device_id: id.to_string(),
            group_id: group.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn prefers_explicit_selection_then_matching_usb_group_then_capture_heuristic() {
        let list = vec![
            dev(0, "default", "g-mic", "Default - Built-in Microphone"),
            dev(1, "id-usb", "g-ms2109", "USB Digital Audio"),
            dev(2, "id-hdmi", "g-card2", "HDMI Capture Audio"),
        ];

        // Explicit choice wins.
        assert_eq!(
            choose_audio_device(&list, Some(2), Some("g-ms2109")).map(|d| d.index),
            Some(2)
        );
        // Matching video groupId wins when no explicit choice.
        assert_eq!(
            choose_audio_device(&list, None, Some("g-ms2109")).map(|d| d.index),
            Some(1)
        );
        // Capture keyword heuristic wins when groupId doesn't match.
        assert_eq!(
            choose_audio_device(&list, None, Some("g-unknown")).map(|d| d.index),
            Some(1)
        );
        // Falls back to first non-default device when no capture keywords exist.
        let generic = vec![
            dev(0, "default", "g0", "Default"),
            dev(1, "id-line", "g1", "Line In"),
        ];
        assert_eq!(
            choose_audio_device(&generic, None, None).map(|d| d.index),
            Some(1)
        );
    }
}
