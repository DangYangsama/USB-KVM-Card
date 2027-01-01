//! Zero-dependency browser audio/video recording via native `MediaRecorder`.
//!
//! Combines the active video `MediaStream` track with optional capture audio tracks,
//! negotiates MP4 or WebM via `MediaRecorder.isTypeSupported`, and downloads the recorded
//! file immediately when stopped (or when the video device disconnects).

use kvm_core::config::RecordingFormatPref;

/// Selected `MediaRecorder` container/codec configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedMime {
    pub mime_type: Option<String>,
    pub extension: &'static str,
    pub label: &'static str,
}

const MP4_AV_CANDIDATES: &[&str] = &[
    "video/mp4;codecs=avc1.42E01E,mp4a.40.2",
    "video/mp4;codecs=avc1,mp4a.40.2",
    "video/mp4;codecs=h264,aac",
    "video/mp4",
];

const MP4_VIDEO_CANDIDATES: &[&str] = &[
    "video/mp4;codecs=avc1.42E01E",
    "video/mp4;codecs=avc1",
    "video/mp4",
];

const WEBM_AV_CANDIDATES: &[&str] = &[
    "video/webm;codecs=vp9,opus",
    "video/webm;codecs=vp8,opus",
    "video/webm;codecs=h264,opus",
    "video/webm",
];

const WEBM_VIDEO_CANDIDATES: &[&str] = &[
    "video/webm;codecs=vp9",
    "video/webm;codecs=vp8",
    "video/webm;codecs=h264",
    "video/webm",
];

/// Selects the best supported `MediaRecorder` MIME type for `pref` and `has_audio`.
pub fn select_recording_mime<F>(
    pref: RecordingFormatPref,
    has_audio: bool,
    is_supported: F,
) -> SelectedMime
where
    F: Fn(&str) -> bool,
{
    let mp4 = if has_audio {
        MP4_AV_CANDIDATES
    } else {
        MP4_VIDEO_CANDIDATES
    };
    let webm = if has_audio {
        WEBM_AV_CANDIDATES
    } else {
        WEBM_VIDEO_CANDIDATES
    };

    let ordered: [&[&str]; 2] = match pref {
        RecordingFormatPref::Auto | RecordingFormatPref::Mp4 => [mp4, webm],
        RecordingFormatPref::Webm => [webm, mp4],
    };

    for group in ordered {
        for &candidate in group {
            if is_supported(candidate) {
                let (extension, label) = container_for_mime(candidate);
                return SelectedMime {
                    mime_type: Some(candidate.to_string()),
                    extension,
                    label,
                };
            }
        }
    }

    SelectedMime {
        mime_type: None,
        extension: "webm",
        label: "WebM",
    }
}

/// Maps a MIME type string (such as `"video/mp4;codecs=..."`) to `(extension, display_label)`.
pub fn container_for_mime(mime: &str) -> (&'static str, &'static str) {
    if mime.to_ascii_lowercase().contains("mp4") {
        ("mp4", "MP4")
    } else {
        ("webm", "WebM")
    }
}

/// Picks a crisp video bitrate for BIOS/BSOD/desktop text readability.
pub fn video_bitrate_for_resolution(width: u32, height: u32) -> u32 {
    let pixels = u64::from(width) * u64::from(height);
    if pixels >= 2560 * 1440 {
        10_000_000
    } else if pixels >= 1920 * 1080 {
        8_000_000
    } else if pixels >= 1280 * 720 {
        4_500_000
    } else {
        2_500_000
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use js_sys::{Array, Function};
    use kvm_core::config::RecordingFormatPref;
    use kvm_ui::{PlatformEvent, RecordingOutcome, Tone};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::spawn_local;
    use web_sys::{
        Blob, BlobEvent, BlobPropertyBag, Event, MediaRecorder, MediaRecorderOptions, MediaStream,
        MediaStreamTrack, RecordingState,
    };
    use web_time::Instant;

    use super::{container_for_mime, select_recording_mime, video_bitrate_for_resolution};
    use crate::audio::WebAudioService;
    use crate::bus::EventBus;
    use crate::config_store::trigger_blob_download;
    use crate::screenshot::local_timestamp;

    struct ActiveRecording {
        recorder: MediaRecorder,
        owned_tracks: Vec<MediaStreamTrack>,
        video_track: Option<MediaStreamTrack>,
        on_data: Option<Closure<dyn FnMut(BlobEvent)>>,
        on_stop: Option<Closure<dyn FnMut(Event)>>,
        on_error: Option<Closure<dyn FnMut(Event)>>,
        on_video_ended: Option<Closure<dyn FnMut(Event)>>,
    }

    struct RecorderInner {
        bus: EventBus,
        generation: u64,
        starting: bool,
        active: Option<ActiveRecording>,
    }

    #[derive(Clone)]
    pub struct WebRecorderService {
        inner: Rc<RefCell<RecorderInner>>,
    }

    pub struct WebRecordingRequest {
        pub video_stream: Option<MediaStream>,
        pub resolution: Option<(u32, u32)>,
        pub audio: WebAudioService,
        pub active_video_group_id: Option<String>,
        pub include_audio: bool,
        pub audio_device_index: Option<u32>,
        pub format: RecordingFormatPref,
    }

    impl WebRecorderService {
        pub fn new(bus: EventBus) -> Self {
            Self {
                inner: Rc::new(RefCell::new(RecorderInner {
                    bus,
                    generation: 0,
                    starting: false,
                    active: None,
                })),
            }
        }

        pub fn start(&self, req: WebRecordingRequest) {
            let WebRecordingRequest {
                video_stream,
                resolution,
                audio,
                active_video_group_id,
                include_audio,
                audio_device_index,
                format,
            } = req;
            let Some(video_stream) = video_stream else {
                self.inner
                    .borrow()
                    .bus
                    .push(PlatformEvent::RecordingChanged {
                        active: false,
                        format: None,
                        with_audio: false,
                        error: Some("no active video stream to record".to_string()),
                    });
                return;
            };

            let generation = {
                let mut inner = self.inner.borrow_mut();
                if inner.active.is_some() || inner.starting {
                    return;
                }
                inner.generation = inner.generation.wrapping_add(1);
                inner.starting = true;
                inner.generation
            };

            let this = self.clone();
            spawn_local(async move {
                // Acquire optional capture audio tracks; fall back to video-only if audio fails.
                let mut owned_tracks: Vec<MediaStreamTrack> = Vec::new();
                if include_audio {
                    match audio
                        .acquire_recording_audio_tracks(audio_device_index, active_video_group_id)
                        .await
                    {
                        Ok(tracks) => owned_tracks = tracks,
                        Err(err) => {
                            log::warn!("recording audio unavailable, continuing video-only: {err}");
                            this.inner.borrow().bus.push(PlatformEvent::Notice {
                                tone: Tone::Warning,
                                text: format!(
                                    "Capture audio unavailable ({err}); recording video only"
                                ),
                            });
                        }
                    }
                }

                // Abort cleanly if stop/shutdown happened while awaiting audio permission.
                {
                    let inner = this.inner.borrow();
                    if inner.generation != generation {
                        stop_tracks(&owned_tracks);
                        return;
                    }
                }

                let combined = match MediaStream::new() {
                    Ok(stream) => stream,
                    Err(err) => {
                        stop_tracks(&owned_tracks);
                        this.fail_start(
                            generation,
                            format_js_error("Cannot create recording MediaStream", &err),
                        );
                        return;
                    }
                };

                let mut primary_video_track: Option<MediaStreamTrack> = None;
                for item in video_stream.get_video_tracks().iter() {
                    if let Ok(track) = item.dyn_into::<MediaStreamTrack>() {
                        combined.add_track(&track);
                        if primary_video_track.is_none() {
                            primary_video_track = Some(track);
                        }
                    }
                }
                if primary_video_track.is_none() {
                    stop_tracks(&owned_tracks);
                    this.fail_start(
                        generation,
                        "video stream has no live video track".to_string(),
                    );
                    return;
                }

                let with_audio = !owned_tracks.is_empty();
                for track in &owned_tracks {
                    combined.add_track(track);
                }

                let selected =
                    select_recording_mime(format, with_audio, MediaRecorder::is_type_supported);
                let opts = MediaRecorderOptions::new();
                if let Some(mime) = selected.mime_type.as_deref() {
                    opts.set_mime_type(mime);
                }
                let (w, h) = resolution.unwrap_or((1920, 1080));
                opts.set_video_bits_per_second(video_bitrate_for_resolution(w, h));
                if with_audio {
                    opts.set_audio_bits_per_second(128_000);
                }

                let recorder = match MediaRecorder::new_with_media_stream_and_media_recorder_options(
                    &combined, &opts,
                ) {
                    Ok(rec) => rec,
                    Err(err) => {
                        stop_tracks(&owned_tracks);
                        this.fail_start(
                            generation,
                            format_js_error("MediaRecorder initialization failed", &err),
                        );
                        return;
                    }
                };

                let resolved_mime = {
                    let reported = recorder.mime_type();
                    if !reported.trim().is_empty() {
                        reported
                    } else {
                        selected
                            .mime_type
                            .clone()
                            .unwrap_or_else(|| "video/webm".to_string())
                    }
                };
                let (extension, format_label) = container_for_mime(&resolved_mime);

                let chunks: Rc<RefCell<Vec<Blob>>> = Rc::new(RefCell::new(Vec::new()));
                let started_at = Instant::now();

                let chunks_for_data = Rc::clone(&chunks);
                let on_data = Closure::wrap(Box::new(move |event: BlobEvent| {
                    if let Some(blob) = event.data() {
                        if blob.size() > 0.0 {
                            chunks_for_data.borrow_mut().push(blob);
                        }
                    }
                }) as Box<dyn FnMut(BlobEvent)>);
                recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));

                let this_for_stop = this.clone();
                let chunks_for_stop = Rc::clone(&chunks);
                let mime_for_stop = resolved_mime.clone();
                let on_stop = Closure::wrap(Box::new(move |_event: Event| {
                    this_for_stop.cleanup_active(generation);
                    let duration_secs = started_at.elapsed().as_secs();
                    let collected = std::mem::take(&mut *chunks_for_stop.borrow_mut());
                    let bus = this_for_stop.inner.borrow().bus.clone();
                    bus.push(PlatformEvent::RecordingChanged {
                        active: false,
                        format: None,
                        with_audio: false,
                        error: None,
                    });
                    if collected.is_empty() {
                        bus.push(PlatformEvent::RecordingFinished(Err(
                            "recording produced no data".to_string(),
                        )));
                        return;
                    }

                    let array = Array::new();
                    for chunk in &collected {
                        array.push(chunk);
                    }
                    let bag = BlobPropertyBag::new();
                    bag.set_type(&mime_for_stop);
                    let blob = match Blob::new_with_blob_sequence_and_options(&array, &bag) {
                        Ok(b) => b,
                        Err(err) => {
                            bus.push(PlatformEvent::RecordingFinished(Err(format_js_error(
                                "Failed to assemble recording Blob",
                                &err,
                            ))));
                            return;
                        }
                    };
                    let bytes = blob.size().max(0.0) as u64;
                    let filename = format!("kvm-{}.{}", local_timestamp(), extension);
                    match trigger_blob_download(&filename, &blob) {
                        Ok(()) => {
                            bus.push(PlatformEvent::RecordingFinished(Ok(RecordingOutcome {
                                path: filename,
                                duration_secs,
                                bytes,
                            })));
                        }
                        Err(msg) => {
                            bus.push(PlatformEvent::RecordingFinished(Err(msg)));
                        }
                    }
                }) as Box<dyn FnMut(Event)>);
                recorder.set_onstop(Some(on_stop.as_ref().unchecked_ref()));

                let this_for_err = this.clone();
                let on_error = Closure::wrap(Box::new(move |event: Event| {
                    this_for_err.cleanup_active(generation);
                    let bus = this_for_err.inner.borrow().bus.clone();
                    let detail = js_sys::Reflect::get(&event, &JsValue::from_str("error"))
                        .ok()
                        .filter(|v| !v.is_undefined() && !v.is_null())
                        .map(|v| format_js_error("MediaRecorder error", &v))
                        .unwrap_or_else(|| "MediaRecorder encountered an error".to_string());
                    bus.push(PlatformEvent::RecordingChanged {
                        active: false,
                        format: None,
                        with_audio: false,
                        error: None,
                    });
                    bus.push(PlatformEvent::RecordingFinished(Err(detail)));
                }) as Box<dyn FnMut(Event)>);
                recorder.set_onerror(Some(on_error.as_ref().unchecked_ref()));

                // Auto-finalize if the capture card is unplugged mid-recording.
                let on_video_ended = if let Some(track) = primary_video_track.as_ref() {
                    let this_for_end = this.clone();
                    let cb = Closure::wrap(Box::new(move |_event: Event| {
                        this_for_end.stop();
                    }) as Box<dyn FnMut(Event)>);
                    let _ = track.add_event_listener_with_callback(
                        "ended",
                        cb.as_ref().unchecked_ref::<Function>(),
                    );
                    Some(cb)
                } else {
                    None
                };

                if let Err(err) = recorder.start_with_time_slice(1000) {
                    if let (Some(track), Some(cb)) =
                        (primary_video_track.as_ref(), on_video_ended.as_ref())
                    {
                        let _ = track.remove_event_listener_with_callback(
                            "ended",
                            cb.as_ref().unchecked_ref::<Function>(),
                        );
                    }
                    stop_tracks(&owned_tracks);
                    this.fail_start(
                        generation,
                        format_js_error("MediaRecorder.start failed", &err),
                    );
                    return;
                }

                let mut inner = this.inner.borrow_mut();
                if inner.generation != generation {
                    let _ = recorder.stop();
                    stop_tracks(&owned_tracks);
                    return;
                }
                inner.starting = false;
                inner.active = Some(ActiveRecording {
                    recorder,
                    owned_tracks,
                    video_track: primary_video_track,
                    on_data: Some(on_data),
                    on_stop: Some(on_stop),
                    on_error: Some(on_error),
                    on_video_ended,
                });
                inner.bus.push(PlatformEvent::RecordingChanged {
                    active: true,
                    format: Some(format_label.to_string()),
                    with_audio,
                    error: None,
                });
            });
        }

        pub fn stop(&self) {
            let recorder = {
                let mut inner = self.inner.borrow_mut();
                if inner.starting {
                    inner.generation = inner.generation.wrapping_add(1);
                    inner.starting = false;
                    inner.bus.push(PlatformEvent::RecordingChanged {
                        active: false,
                        format: None,
                        with_audio: false,
                        error: None,
                    });
                    return;
                }
                inner.active.as_ref().map(|active| active.recorder.clone())
            };
            if let Some(recorder) = recorder {
                if recorder.state() != RecordingState::Inactive {
                    let _ = recorder.stop();
                }
            }
        }

        pub fn shutdown(&self) {
            self.stop();
            let mut inner = self.inner.borrow_mut();
            inner.generation = inner.generation.wrapping_add(1);
            inner.starting = false;
            if let Some(active) = inner.active.take() {
                detach_active(active);
            }
        }

        fn fail_start(&self, generation: u64, message: String) {
            let mut inner = self.inner.borrow_mut();
            if inner.generation != generation {
                return;
            }
            inner.starting = false;
            inner.bus.push(PlatformEvent::RecordingChanged {
                active: false,
                format: None,
                with_audio: false,
                error: Some(message),
            });
        }

        fn cleanup_active(&self, generation: u64) {
            let mut inner = self.inner.borrow_mut();
            if inner.generation != generation {
                return;
            }
            if let Some(active) = inner.active.take() {
                detach_active(active);
            }
        }
    }

    fn detach_active(mut active: ActiveRecording) {
        if let (Some(track), Some(cb)) = (active.video_track.take(), active.on_video_ended.take()) {
            let _ = track.remove_event_listener_with_callback(
                "ended",
                cb.as_ref().unchecked_ref::<Function>(),
            );
        }
        active.recorder.set_ondataavailable(None);
        active.recorder.set_onstop(None);
        active.recorder.set_onerror(None);
        active.on_data = None;
        active.on_stop = None;
        active.on_error = None;
        stop_tracks(&active.owned_tracks);
    }

    fn stop_tracks(tracks: &[MediaStreamTrack]) {
        for track in tracks {
            track.stop();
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
pub use web::{WebRecorderService, WebRecordingRequest};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_and_mp4_prefer_mp4_and_fall_back_to_webm() {
        let all_supported = |_: &str| true;
        let auto = select_recording_mime(RecordingFormatPref::Auto, true, all_supported);
        assert_eq!(auto.extension, "mp4");
        assert_eq!(auto.label, "MP4");

        let webm_only = |mime: &str| mime.starts_with("video/webm");
        let fallback = select_recording_mime(RecordingFormatPref::Mp4, true, webm_only);
        assert_eq!(fallback.extension, "webm");
        assert_eq!(fallback.label, "WebM");
        assert_eq!(
            fallback.mime_type.as_deref(),
            Some("video/webm;codecs=vp9,opus")
        );
    }

    #[test]
    fn webm_preference_selects_webm_first() {
        let all_supported = |_: &str| true;
        let chosen = select_recording_mime(RecordingFormatPref::Webm, false, all_supported);
        assert_eq!(chosen.extension, "webm");
        assert_eq!(chosen.mime_type.as_deref(), Some("video/webm;codecs=vp9"));
    }

    #[test]
    fn unknown_browser_support_falls_back_to_default_mime() {
        let none_supported = |_: &str| false;
        let chosen = select_recording_mime(RecordingFormatPref::Auto, true, none_supported);
        assert_eq!(chosen.mime_type, None);
        assert_eq!(chosen.extension, "webm");
    }

    #[test]
    fn video_bitrate_scales_with_resolution() {
        assert!(video_bitrate_for_resolution(1920, 1080) > video_bitrate_for_resolution(1280, 720));
        assert!(video_bitrate_for_resolution(1280, 720) > video_bitrate_for_resolution(640, 480));
    }
}
