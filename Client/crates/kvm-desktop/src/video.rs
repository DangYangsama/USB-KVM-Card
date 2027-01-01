//! Capture thread: one device, newest frame in one slot, explicit mode selection.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kvm_core::config::VideoFormatPref;
use kvm_core::LinkState;
use kvm_ui::{PlatformEvent, Tone, VideoDevice, VideoFrame, VideoInfo, VideoMode};
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};
use nokhwa::Camera;

use crate::bus::EventBus;

/// Skip decode after 750 ms of unconsumed frames, but keep reading so the driver never stalls.
const SUSPEND_DECODE_AFTER: Duration = Duration::from_millis(750);

/// Full-resolution copy of the newest frame for screenshots.
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    /// Shared with the frame slot, so a snapshot never copies pixels.
    pub rgb: Arc<[u8]>,
}

/// Full-resolution RGB8 frame tapped for desktop video recording without copying pixels.
pub struct RecordedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Arc<[u8]>,
    pub captured_at: Instant,
}

pub(crate) enum VideoCommand {
    Enumerate,
    ListModes {
        index: u32,
        name: String,
    },
    Start {
        index: u32,
        name: String,
        mode: VideoMode,
        format: VideoFormatPref,
    },
    Stop,
    Shutdown,
}

pub struct VideoService {
    /// Dropped by `shutdown()` so a full queue cannot keep the worker alive.
    sender: Option<SyncSender<VideoCommand>>,
    frame: Arc<Mutex<Option<VideoFrame>>>,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    active_info: Arc<Mutex<Option<VideoInfo>>>,
    recorder_sink: Arc<Mutex<Option<SyncSender<RecordedVideoFrame>>>>,
    handle: Option<JoinHandle<()>>,
}

impl VideoService {
    pub fn spawn(bus: EventBus) -> Self {
        let (sender, receiver) = sync_channel::<VideoCommand>(16);
        let frame = Arc::new(Mutex::new(None));
        let snapshot = Arc::new(Mutex::new(None));
        let active_info = Arc::new(Mutex::new(None));
        let recorder_sink = Arc::new(Mutex::new(None));
        let worker_frame = Arc::clone(&frame);
        let worker_snapshot = Arc::clone(&snapshot);
        let worker_info = Arc::clone(&active_info);
        let worker_recorder = Arc::clone(&recorder_sink);
        let handle = std::thread::Builder::new()
            .name("kvm-video".to_string())
            .spawn(move || {
                worker(
                    receiver,
                    bus,
                    worker_frame,
                    worker_snapshot,
                    worker_info,
                    worker_recorder,
                )
            })
            .expect("spawn video worker");
        Self {
            sender: Some(sender),
            frame,
            snapshot,
            active_info,
            recorder_sink,
            handle: Some(handle),
        }
    }

    pub fn try_send(&self, command: VideoCommand) -> Result<(), ()> {
        let Some(sender) = &self.sender else {
            return Err(());
        };
        sender.try_send(command).map_err(|error| {
            log::warn!("video command dropped: {error}");
        })
    }

    pub fn take_frame(&self) -> Option<VideoFrame> {
        self.frame
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }

    /// Share the newest frame at full resolution; the buffer is refcounted, not copied.
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|snapshot| Snapshot {
                width: snapshot.width,
                height: snapshot.height,
                rgb: Arc::clone(&snapshot.rgb),
            })
    }

    /// Active negotiated video mode, if a capture stream is running.
    pub fn active_info(&self) -> Option<VideoInfo> {
        self.active_info
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Installs or clears the non-blocking frame sink used by the MP4 recorder.
    pub fn set_recorder_sink(&self, sink: Option<SyncSender<RecordedVideoFrame>>) {
        *self
            .recorder_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = sink;
    }

    pub fn shutdown(&mut self) {
        self.set_recorder_sink(None);
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(VideoCommand::Shutdown);
        }
        // Closing the channel unblocks a worker whose full queue missed `Shutdown`.
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VideoService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker(
    receiver: Receiver<VideoCommand>,
    bus: EventBus,
    frame: Arc<Mutex<Option<VideoFrame>>>,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    active_info: Arc<Mutex<Option<VideoInfo>>>,
    recorder_sink: Arc<Mutex<Option<SyncSender<RecordedVideoFrame>>>>,
) {
    // Track the open index so mode queries never report the open camera's capabilities.
    let mut camera: Option<(Camera, u32, VideoInfo)> = None;
    let mut sequence: u64 = 0;
    // Set when a decoded frame starts waiting, so a hidden window can stop the decode.
    let mut unconsumed_since: Option<Instant> = None;
    loop {
        match receiver.try_recv() {
            Ok(command) => {
                if !handle_command(
                    command,
                    &mut camera,
                    &bus,
                    &frame,
                    &snapshot,
                    &active_info,
                    &recorder_sink,
                ) {
                    break;
                }
                continue;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }

        let Some((opened, _, _)) = camera.as_mut() else {
            // With no camera, block on `recv`: no idle wakeups, instant commands.
            match receiver.recv() {
                Ok(command) => {
                    if !handle_command(
                        command,
                        &mut camera,
                        &bus,
                        &frame,
                        &snapshot,
                        &active_info,
                        &recorder_sink,
                    ) {
                        break;
                    }
                    continue;
                }
                Err(_) => break,
            }
        };

        // Keep decoding continuously while recording, even if the window is minimized/occluded.
        let recording_active = recorder_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some();
        let pending = frame
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some();
        let suspended =
            !recording_active && track_consumption(&mut unconsumed_since, pending, Instant::now());

        match opened.frame() {
            Ok(buffer) => {
                if suspended {
                    // The device was read, so the driver has room; only RGB conversion was skipped.
                    continue;
                }
                sequence += 1;
                match decode(buffer, sequence, &frame, &snapshot, &recorder_sink) {
                    Ok(()) => bus.wake(),
                    Err(message) => log::warn!("frame decode failed: {message}"),
                }
            }
            Err(error) => {
                let message = classify(&error.to_string());
                log::warn!("capture stopped: {message}");
                let _ = opened.stop_stream();
                camera = None;
                active_info
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                recorder_sink
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                bus.push(PlatformEvent::VideoChanged {
                    state: LinkState::Failed(message),
                    info: None,
                });
            }
        }
    }
    if let Some((mut opened, _, _)) = camera {
        let _ = opened.stop_stream();
    }
}

/// Returns `false` when the worker must stop.
fn handle_command(
    command: VideoCommand,
    camera: &mut Option<(Camera, u32, VideoInfo)>,
    bus: &EventBus,
    frame: &Arc<Mutex<Option<VideoFrame>>>,
    snapshot: &Arc<Mutex<Option<Snapshot>>>,
    active_info: &Arc<Mutex<Option<VideoInfo>>>,
    recorder_sink: &Arc<Mutex<Option<SyncSender<RecordedVideoFrame>>>>,
) -> bool {
    match command {
        VideoCommand::Enumerate => enumerate(bus),
        VideoCommand::ListModes { index, name } => {
            // Reuse the open camera only for the same index: a second handle is refused as busy.
            let modes = match camera.as_mut() {
                Some((open, open_index, _)) if *open_index == index => supported_modes(open),
                _ => match open_camera(index) {
                    Ok(mut probe) => supported_modes(&mut probe),
                    Err(message) => {
                        bus.push(PlatformEvent::Notice {
                            tone: Tone::Warning,
                            text: message,
                        });
                        Vec::new()
                    }
                },
            };
            // Users see (w, h, fps); collapse per-format duplicates so rows stay distinct.
            let unique = unique_video_modes(&modes);
            log::info!("{} reports {} mode(s)", name, unique.len());
            bus.push(PlatformEvent::VideoModes {
                device_index: index,
                device_name: name,
                modes: unique,
            });
        }
        VideoCommand::Start {
            index,
            name,
            mode,
            format,
        } => {
            if let Some((mut previous, _, _)) = camera.take() {
                let _ = previous.stop_stream();
            }
            active_info
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            match start_camera(index, name, mode, format) {
                Ok((opened, info)) => {
                    *active_info
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(info.clone());
                    bus.push(PlatformEvent::VideoChanged {
                        state: LinkState::Ready,
                        info: Some(info.clone()),
                    });
                    *camera = Some((opened, index, info));
                }
                Err(message) => {
                    bus.push(PlatformEvent::VideoChanged {
                        state: LinkState::Failed(message),
                        info: None,
                    });
                }
            }
        }
        VideoCommand::Stop => {
            if let Some((mut opened, _, _)) = camera.take() {
                let _ = opened.stop_stream();
            }
            active_info
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            recorder_sink
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            frame
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            snapshot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            bus.push(PlatformEvent::VideoChanged {
                state: LinkState::Disconnected,
                info: None,
            });
        }
        VideoCommand::Shutdown => return false,
    }
    true
}

fn enumerate(bus: &EventBus) {
    match nokhwa::query(ApiBackend::Auto) {
        Ok(list) => {
            let devices: Vec<VideoDevice> = list
                .iter()
                .enumerate()
                .map(|(index, info)| VideoDevice::new(index as u32, info.human_name()))
                .collect();
            bus.push(PlatformEvent::VideoDevices(devices));
        }
        Err(error) => bus.push(PlatformEvent::Notice {
            tone: Tone::Warning,
            text: format!("Cannot list capture devices: {error}"),
        }),
    }
}

/// Open with progressively wider requests; the real format is applied afterwards.
fn open_camera(index: u32) -> Result<Camera, String> {
    let mut last_error = String::new();
    for attempt in 0..3 {
        let request = match attempt {
            // Highest resolution first: never start in a small mode by accident.
            0 => RequestedFormatType::AbsoluteHighestResolution,
            1 => RequestedFormatType::AbsoluteHighestFrameRate,
            _ => RequestedFormatType::None,
        };
        match Camera::new(
            CameraIndex::Index(index),
            RequestedFormat::new::<RgbFormat>(request),
        ) {
            Ok(camera) => return Ok(camera),
            Err(error) => {
                last_error = classify(&error.to_string());
                log::debug!("camera open attempt {attempt} failed: {last_error}");
            }
        }
    }
    Err(last_error)
}

/// Every mode the device offers, largest first.
fn supported_modes(camera: &mut Camera) -> Vec<CameraFormat> {
    let mut formats = camera.compatible_camera_formats().unwrap_or_default();

    if formats.is_empty() {
        // Some backends only answer the per-format query.
        if let Ok(fourccs) = camera.compatible_fourcc() {
            for fourcc in fourccs {
                if let Ok(map) = camera.compatible_list_by_resolution(fourcc) {
                    for (resolution, rates) in map {
                        for fps in rates {
                            formats.push(CameraFormat::new(resolution, fourcc, fps));
                        }
                    }
                }
            }
        }
    }

    let mut unique: Vec<CameraFormat> = Vec::with_capacity(formats.len());
    for format in formats {
        if !unique.iter().any(|existing| {
            existing.width() == format.width()
                && existing.height() == format.height()
                && existing.frame_rate() == format.frame_rate()
                && existing.format() == format.format()
        }) {
            unique.push(format);
        }
    }
    unique.sort_by_key(|format| {
        std::cmp::Reverse((format.width(), format.height(), format.frame_rate()))
    });
    unique
}

/// Collapse per-pixel-format capabilities into the distinct modes the UI shows.
fn unique_video_modes(formats: &[CameraFormat]) -> Vec<VideoMode> {
    let mut unique: Vec<VideoMode> = Vec::with_capacity(formats.len());
    for format in formats {
        let mode = VideoMode::new(format.width(), format.height(), format.frame_rate());
        if !unique.contains(&mode) {
            unique.push(mode);
        }
    }
    unique
}

fn start_camera(
    index: u32,
    name: String,
    request: VideoMode,
    preference: VideoFormatPref,
) -> Result<(Camera, VideoInfo), String> {
    let mut camera = open_camera(index)?;

    let available = supported_modes(&mut camera);
    if let Some(chosen) = choose_format(&available, request, preference) {
        log::info!(
            "requested {}; device offers {} mode(s), choosing {}",
            describe_request(request),
            available.len(),
            describe_format(&chosen),
        );
        // Ask for exactly that format; `Exact` fails rather than falling back silently.
        let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(chosen));
        if let Err(error) = camera.set_camera_requset(exact) {
            log::warn!("cannot switch to {}: {error}", describe_format(&chosen));
        }
    } else {
        log::warn!("device reported no usable mode; keeping its default");
    }

    camera
        .open_stream()
        .map_err(|error| classify(&error.to_string()))?;

    // Report what the device really delivers, never what was requested.
    let actual = camera.camera_format();
    log::info!(
        "video running at {}x{} @ {}fps {}",
        actual.width(),
        actual.height(),
        actual.frame_rate(),
        actual.format()
    );
    let info = VideoInfo {
        device: name,
        actual: VideoMode::new(actual.width(), actual.height(), actual.frame_rate()),
        format: actual.format().to_string(),
    };
    Ok((camera, info))
}

/// Resolution dominates, then format preference, then frame rate; sharpness beats fps.
fn choose_format(
    available: &[CameraFormat],
    request: VideoMode,
    preference: VideoFormatPref,
) -> Option<CameraFormat> {
    let highest = request.width == 0 || request.height == 0;
    available.iter().copied().min_by(|left, right| {
        let a = score(*left, request, preference, highest);
        let b = score(*right, request, preference, highest);
        a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
    })
}

fn score(
    format: CameraFormat,
    request: VideoMode,
    preference: VideoFormatPref,
    highest: bool,
) -> f32 {
    let width = format.width().max(1);
    let height = format.height().max(1);

    let resolution_penalty = if highest {
        // "Highest available": the largest area wins, so use a negative score.
        -((width as f32 * height as f32) / 1_000_000.0)
    } else if width == request.width && height == request.height {
        0.0
    } else {
        let wanted_width = request.width.max(1) as f32;
        let wanted_height = request.height.max(1) as f32;
        let wanted = wanted_width * wanted_height;
        let offered = width as f32 * height as f32;
        let area = (offered / wanted).ln().abs();
        // A 4:3 mode with similar pixel count is a poor 16:9 substitute (letterboxed/distorted).
        let wanted_aspect = wanted_width / wanted_height;
        let offered_aspect = width as f32 / height as f32;
        let aspect = (offered_aspect / wanted_aspect).ln().abs();
        area + aspect * 0.5
    };

    let format_penalty = match (preference, format.format()) {
        (VideoFormatPref::Mjpeg, FrameFormat::MJPEG)
        | (VideoFormatPref::Yuyv, FrameFormat::YUYV)
        | (VideoFormatPref::Nv12, FrameFormat::NV12)
        | (VideoFormatPref::Any, FrameFormat::MJPEG) => 0.0,
        (VideoFormatPref::Any, FrameFormat::YUYV) => 0.5,
        (VideoFormatPref::Any, FrameFormat::NV12) => 0.75,
        (VideoFormatPref::Mjpeg, FrameFormat::YUYV)
        | (VideoFormatPref::Yuyv, FrameFormat::MJPEG) => 1.0,
        // NV12, GRAY, RAWRGB are decodable but not preferred; a mismatch is still usable.
        _ => 2.0,
    };

    let fps_penalty = if highest {
        // Resolution dominates, but 60 fps wins a tie against 30 fps at the same size.
        -(format.frame_rate() as f32) / 10_000.0
    } else if request.fps == 0 {
        0.0
    } else {
        (format.frame_rate() as f32 - request.fps as f32).abs() / 100.0
    };

    resolution_penalty * 100.0 + format_penalty * 10.0 + fps_penalty
}

fn describe_format(format: &CameraFormat) -> String {
    format!(
        "{}x{} @ {}fps {}",
        format.width(),
        format.height(),
        format.frame_rate(),
        format.format()
    )
}

fn describe_request(request: VideoMode) -> String {
    if request.width == 0 || request.height == 0 {
        "highest available".to_string()
    } else {
        format!("{}x{} @ {}fps", request.width, request.height, request.fps)
    }
}

fn decode(
    buffer: nokhwa::Buffer,
    sequence: u64,
    frame: &Arc<Mutex<Option<VideoFrame>>>,
    snapshot: &Arc<Mutex<Option<Snapshot>>>,
    recorder_sink: &Arc<Mutex<Option<SyncSender<RecordedVideoFrame>>>>,
) -> Result<(), String> {
    let image = buffer
        .decode_image::<RgbFormat>()
        .map_err(|error| error.to_string())?;
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err("decoded frame is empty".to_string());
    }
    let captured_at = Instant::now();
    // One allocation, shared across frame slot, snapshot, and active recorder (no pixel copies).
    let rgb: Arc<[u8]> = image.into_raw().into();

    if let Some(sink) = recorder_sink
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        let _ = sink.try_send(RecordedVideoFrame {
            width,
            height,
            rgb: Arc::clone(&rgb),
            captured_at,
        });
    }

    // Newest frame wins: an older unconsumed frame is simply dropped.
    *frame.lock().unwrap_or_else(|error| error.into_inner()) = Some(VideoFrame {
        width,
        height,
        rgb: Arc::clone(&rgb),
        sequence,
    });
    *snapshot.lock().unwrap_or_else(|error| error.into_inner()) =
        Some(Snapshot { width, height, rgb });
    Ok(())
}

/// Decide whether to skip decode after frames sat unconsumed; `since` resets when drained.
fn track_consumption(since: &mut Option<Instant>, pending: bool, now: Instant) -> bool {
    match (pending, *since) {
        (false, _) => {
            *since = None;
            false
        }
        (true, None) => {
            *since = Some(now);
            false
        }
        (true, Some(first)) => now.saturating_duration_since(first) > SUSPEND_DECODE_AFTER,
    }
}

/// Turn a backend error into a message a user can act on.
fn classify(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("busy") || lower.contains("in use") || lower.contains("access") {
        format!("capture device is in use by another program ({text})")
    } else if lower.contains("not found") || lower.contains("no such") {
        format!("capture device not found ({text})")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::Resolution;

    fn format(width: u32, height: u32, fps: u32, fourcc: FrameFormat) -> CameraFormat {
        CameraFormat::new(Resolution::new(width, height), fourcc, fps)
    }

    fn device_modes() -> Vec<CameraFormat> {
        vec![
            format(640, 480, 60, FrameFormat::MJPEG),
            format(1280, 720, 60, FrameFormat::MJPEG),
            format(1280, 720, 30, FrameFormat::MJPEG),
            format(1920, 1080, 30, FrameFormat::MJPEG),
            format(1920, 1080, 60, FrameFormat::YUYV),
        ]
    }

    #[test]
    fn exact_resolution_beats_a_higher_frame_rate() {
        let chosen = choose_format(
            &device_modes(),
            VideoMode::new(1920, 1080, 30),
            VideoFormatPref::Any,
        )
        .expect("a mode");
        assert_eq!(chosen.width(), 1920);
        assert_eq!(chosen.height(), 1080);
        assert_eq!(chosen.frame_rate(), 30);
        assert_eq!(chosen.format(), FrameFormat::MJPEG);
    }

    #[test]
    fn unsupported_request_keeps_the_closest_larger_area() {
        // 2560x1440 is not offered; 1920x1080 is closer than 1280x720.
        let chosen = choose_format(
            &device_modes(),
            VideoMode::new(2560, 1440, 30),
            VideoFormatPref::Any,
        )
        .expect("a mode");
        assert_eq!(chosen.width(), 1920);
        assert_eq!(chosen.height(), 1080);
    }

    #[test]
    fn explicit_yuyv_is_honoured_at_the_same_resolution() {
        let chosen = choose_format(
            &device_modes(),
            VideoMode::new(1920, 1080, 60),
            VideoFormatPref::Yuyv,
        )
        .expect("a mode");
        assert_eq!(chosen.format(), FrameFormat::YUYV);
        assert_eq!(chosen.width(), 1920);
    }

    #[test]
    fn highest_available_picks_the_largest_area() {
        let chosen = choose_format(
            &device_modes(),
            VideoMode::new(0, 0, 0),
            VideoFormatPref::Any,
        )
        .expect("a mode");
        assert_eq!(chosen.width(), 1920);
        assert_eq!(chosen.height(), 1080);
    }

    #[test]
    fn empty_capability_list_is_not_a_panic() {
        assert_eq!(
            choose_format(&[], VideoMode::new(1920, 1080, 30), VideoFormatPref::Any),
            None
        );
    }

    #[test]
    fn busy_devices_are_explained_in_plain_words() {
        let message = classify("Device or resource busy");
        assert!(message.contains("in use"), "{message}");
    }

    #[test]
    fn duplicate_modes_from_several_pixel_formats_are_collapsed() {
        let formats = [
            format(1920, 1080, 30, FrameFormat::MJPEG),
            format(1920, 1080, 30, FrameFormat::YUYV),
            format(1920, 1080, 30, FrameFormat::NV12),
            format(1920, 1080, 60, FrameFormat::MJPEG),
        ];
        assert_eq!(
            unique_video_modes(&formats),
            vec![
                VideoMode::new(1920, 1080, 30),
                VideoMode::new(1920, 1080, 60),
            ],
            "the dropdown must not show the same mode once per pixel format"
        );
    }

    #[test]
    fn highest_available_breaks_a_resolution_tie_by_frame_rate() {
        let formats = [
            format(1920, 1080, 30, FrameFormat::MJPEG),
            format(1920, 1080, 60, FrameFormat::MJPEG),
        ];
        let chosen =
            choose_format(&formats, VideoMode::new(0, 0, 0), VideoFormatPref::Any).expect("a mode");
        assert_eq!(chosen.frame_rate(), 60);
        assert_eq!(chosen.width(), 1920);
    }

    #[test]
    fn a_mismatched_aspect_ratio_loses_against_the_requested_one() {
        let formats = [
            // 4:3 and 16:9 with a very similar pixel count.
            format(1600, 1200, 30, FrameFormat::MJPEG),
            format(1920, 1080, 30, FrameFormat::MJPEG),
        ];
        let chosen = choose_format(
            &formats,
            VideoMode::new(1920, 1080, 30),
            VideoFormatPref::Any,
        )
        .expect("a mode");
        assert_eq!(chosen.width(), 1920);
        assert_eq!(chosen.height(), 1080);
    }

    #[test]
    fn nv12_can_be_requested_explicitly() {
        let formats = [
            format(1280, 720, 30, FrameFormat::MJPEG),
            format(1280, 720, 30, FrameFormat::NV12),
        ];
        let chosen = choose_format(
            &formats,
            VideoMode::new(1280, 720, 30),
            VideoFormatPref::Nv12,
        )
        .expect("a mode");
        assert_eq!(chosen.format(), FrameFormat::NV12);
    }

    #[test]
    fn unknown_errors_are_passed_through() {
        assert_eq!(classify("weird backend failure"), "weird backend failure");
    }

    #[test]
    fn decoding_is_only_suspended_while_nobody_takes_frames() {
        let start = Instant::now();
        let mut since = None;

        assert!(!track_consumption(&mut since, false, start));
        assert!(since.is_none());

        // A frame is left waiting: start the clock but keep decoding this time.
        assert!(!track_consumption(&mut since, true, start));
        assert!(since.is_some());
        assert!(!track_consumption(
            &mut since,
            true,
            start + SUSPEND_DECODE_AFTER / 2
        ));

        // Still nobody consumed it: skip the conversion.
        assert!(track_consumption(
            &mut since,
            true,
            start + SUSPEND_DECODE_AFTER * 2
        ));

        // The interface took the frame again, so decoding resumes.
        assert!(!track_consumption(
            &mut since,
            false,
            start + SUSPEND_DECODE_AFTER * 3
        ));
        assert!(since.is_none());
    }
}
