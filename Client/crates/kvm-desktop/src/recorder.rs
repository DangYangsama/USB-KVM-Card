//! Native Windows Media Foundation (`IMFSinkWriter`) MP4 recorder (H.264 + AAC).
//!
//! Uses only Windows 10/11 built-in Media Foundation APIs — zero external binaries or DLLs.
//! RGB24 frames tapped from `video.rs` are converted to NV12 and muxed with optional 48 kHz
//! stereo PCM chunks tapped from `audio.rs` into a standard `.mp4` file.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kvm_ui::{PlatformEvent, RecordingOutcome, Tone};
use windows::core::PCWSTR;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSinkWriter, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video, MFShutdown, MFStartup,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFSTARTUP_NOSOCKET, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_TRANSCODE_CONTAINERTYPE, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::audio::{RecordedAudioChunk, RECORDING_AUDIO_SAMPLE_RATE};
use crate::bus::EventBus;
use crate::video::RecordedVideoFrame;

const HNS_PER_SECOND: i64 = 10_000_000;
const AUDIO_CHANNELS: u32 = 2;
const AUDIO_BITS_PER_SAMPLE: u32 = 16;
const AUDIO_BLOCK_ALIGN: u32 = AUDIO_CHANNELS * (AUDIO_BITS_PER_SAMPLE / 8);

/// Packs a `(high, low)` pair into a Media Foundation `UINT64` attribute (frame size / ratio).
pub const fn pack_u64(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

/// Rounds dimensions down to even values required by H.264 / NV12 4:2:0 subsampling.
pub const fn even_dimensions(width: u32, height: u32) -> (u32, u32) {
    (width & !1, height & !1)
}

/// Picks a crisp H.264 target bitrate for readable BIOS/BSOD/desktop text.
pub const fn video_bitrate(width: u32, height: u32, fps: u32) -> u32 {
    let pixels = (width as u64) * (height as u64);
    let base = if pixels >= 2560 * 1440 {
        12_000_000
    } else if pixels >= 1920 * 1080 {
        8_000_000
    } else if pixels >= 1280 * 720 {
        4_500_000
    } else {
        2_500_000
    };
    if fps >= 50 {
        base + base / 4
    } else {
        base
    }
}

/// Converts a top-down RGB24 buffer into top-down NV12 (studio-range BT.601 Y plane + interleaved UV).
///
/// `src_width` / `src_height` may be larger than or equal to `(dst_width, dst_height)` (for example,
/// when odd capture dimensions are cropped by 1 pixel to satisfy H.264's even-dimension requirement).
pub fn rgb24_to_nv12(
    src_width: u32,
    src_height: u32,
    rgb: &[u8],
    dst_width: u32,
    dst_height: u32,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let w = dst_width as usize;
    let h = dst_height as usize;
    let sw = src_width as usize;
    let sh = src_height as usize;
    if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
        return Err(format!(
            "NV12 dimensions must be non-zero even numbers ({w}x{h})"
        ));
    }
    if sw < w || sh < h {
        return Err(format!(
            "frame resolution changed ({sw}x{sh} smaller than {w}x{h})"
        ));
    }
    let required_rgb = sw
        .checked_mul(sh)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| "RGB buffer size overflow".to_string())?;
    if rgb.len() < required_rgb {
        return Err("RGB buffer shorter than expected".to_string());
    }

    let y_len = w * h;
    let uv_len = y_len / 2;
    let total = y_len + uv_len;
    out.resize(total, 0);
    let (y_plane, uv_plane) = out.split_at_mut(y_len);
    let src_stride = sw * 3;

    // Luma plane (Y)
    for y in 0..h {
        let src_row = &rgb[y * src_stride..y * src_stride + w * 3];
        let dst_row = &mut y_plane[y * w..(y + 1) * w];
        for (x, px) in src_row.as_chunks::<3>().0.iter().enumerate() {
            let r = i32::from(px[0]);
            let g = i32::from(px[1]);
            let b = i32::from(px[2]);
            dst_row[x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
        }
    }

    // Subsampled interleaved chroma plane (U, V per 2x2 block)
    for by in 0..(h / 2) {
        let row0 = &rgb[(by * 2) * src_stride..(by * 2) * src_stride + w * 3];
        let row1 = &rgb[(by * 2 + 1) * src_stride..(by * 2 + 1) * src_stride + w * 3];
        let dst_uv = &mut uv_plane[by * w..(by + 1) * w];
        for bx in 0..(w / 2) {
            let i0 = bx * 6;
            let r = (i32::from(row0[i0])
                + i32::from(row0[i0 + 3])
                + i32::from(row1[i0])
                + i32::from(row1[i0 + 3])
                + 2)
                >> 2;
            let g = (i32::from(row0[i0 + 1])
                + i32::from(row0[i0 + 4])
                + i32::from(row1[i0 + 1])
                + i32::from(row1[i0 + 4])
                + 2)
                >> 2;
            let b = (i32::from(row0[i0 + 2])
                + i32::from(row0[i0 + 5])
                + i32::from(row1[i0 + 2])
                + i32::from(row1[i0 + 5])
                + 2)
                >> 2;
            let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
            dst_uv[bx * 2] = u;
            dst_uv[bx * 2 + 1] = v;
        }
    }

    Ok(())
}

pub struct RecordingSessionConfig {
    pub output_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_rx: Receiver<RecordedVideoFrame>,
    pub audio_rx: Option<Receiver<RecordedAudioChunk>>,
    pub audio_ready_rx: Option<Receiver<Result<(), String>>>,
}

struct ActiveHandle {
    stop_flag: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub struct DesktopRecorderService {
    active: Option<ActiveHandle>,
}

impl DesktopRecorderService {
    pub fn new() -> Self {
        Self { active: None }
    }

    pub fn is_active(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|h| !h.finished.load(Ordering::Acquire))
    }

    /// Starts encoding on a dedicated worker thread; never blocks the UI thread.
    pub fn start(
        &mut self,
        cfg: RecordingSessionConfig,
        bus: EventBus,
        on_end: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        self.reap_finished();
        if self.is_active() {
            return Err("a recording is already in progress".to_string());
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let worker_finished = Arc::clone(&finished);

        let thread = std::thread::Builder::new()
            .name("kvm-recorder".to_string())
            .spawn(move || {
                run_recorder(cfg, worker_stop, bus);
                worker_finished.store(true, Ordering::Release);
                on_end();
            })
            .map_err(|err| format!("cannot start recording thread: {err}"))?;

        self.active = Some(ActiveHandle {
            stop_flag,
            finished,
            thread: Some(thread),
        });
        Ok(())
    }

    /// Signals the active recorder to finalize and flush its MP4 file asynchronously.
    pub fn request_stop(&mut self) {
        self.reap_finished();
        if let Some(active) = self.active.as_ref() {
            active.stop_flag.store(true, Ordering::Release);
        }
    }

    /// Blocks until the active recorder finalizes and closes the MP4 file (used during shutdown).
    pub fn shutdown(&mut self) {
        if let Some(mut active) = self.active.take() {
            active.stop_flag.store(true, Ordering::Release);
            if let Some(thread) = active.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn reap_finished(&mut self) {
        let done = self
            .active
            .as_ref()
            .is_some_and(|h| h.finished.load(Ordering::Acquire));
        if done {
            if let Some(mut active) = self.active.take() {
                if let Some(thread) = active.thread.take() {
                    let _ = thread.join();
                }
            }
        }
    }
}

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { uninit: false })
        } else {
            Err(format!("COM initialization failed: {hr}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct MfGuard;

impl MfGuard {
    fn start() -> Result<Self, String> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }
            .map_err(|err| format!("Media Foundation startup failed: {err}"))?;
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

fn run_recorder(cfg: RecordingSessionConfig, stop_flag: Arc<AtomicBool>, bus: EventBus) {
    let RecordingSessionConfig {
        output_path,
        width,
        height,
        fps,
        video_rx,
        mut audio_rx,
        audio_ready_rx,
    } = cfg;

    if let Some(ready_rx) = audio_ready_rx {
        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                log::warn!("recording audio unavailable, continuing video-only: {err}");
                bus.push(PlatformEvent::Notice {
                    tone: Tone::Warning,
                    text: format!("Capture audio unavailable ({err}); recording video only"),
                });
                audio_rx = None;
            }
            Err(_) => {
                log::warn!("timed out waiting for capture audio tap; continuing video-only");
                audio_rx = None;
            }
        }
    }

    let (even_w, even_h) = even_dimensions(width, height);
    if even_w < 16 || even_h < 16 {
        bus.push(PlatformEvent::RecordingChanged {
            active: false,
            format: None,
            with_audio: false,
            error: Some(format!(
                "video resolution {width}x{height} is too small for MP4 encoding"
            )),
        });
        return;
    }
    let fps = fps.clamp(1, 120);

    let _com = match ComGuard::init() {
        Ok(guard) => guard,
        Err(message) => {
            bus.push(PlatformEvent::RecordingChanged {
                active: false,
                format: None,
                with_audio: false,
                error: Some(message),
            });
            return;
        }
    };
    let _mf = match MfGuard::start() {
        Ok(guard) => guard,
        Err(message) => {
            bus.push(PlatformEvent::RecordingChanged {
                active: false,
                format: None,
                with_audio: false,
                error: Some(message),
            });
            return;
        }
    };

    let (writer, video_stream, audio_stream) =
        match create_sink_writer(&output_path, even_w, even_h, fps, audio_rx.is_some(), &bus) {
            Ok(ready) => ready,
            Err(message) => {
                let _ = std::fs::remove_file(&output_path);
                bus.push(PlatformEvent::RecordingChanged {
                    active: false,
                    format: None,
                    with_audio: false,
                    error: Some(message),
                });
                return;
            }
        };

    if audio_stream.is_none() {
        audio_rx = None;
    }

    let with_audio = audio_stream.is_some();
    bus.push(PlatformEvent::RecordingChanged {
        active: true,
        format: Some("MP4".to_string()),
        with_audio,
        error: None,
    });

    let nominal_frame_hns = (HNS_PER_SECOND / i64::from(fps)).max(10_000);
    let mut nv12_buf: Vec<u8> = Vec::with_capacity((even_w * even_h * 3 / 2) as usize);
    let mut start_instant: Option<Instant> = None;
    let mut last_video_pts: Option<i64> = None;
    let mut video_frames_written: u64 = 0;
    let mut audio_frames_written: u64 = 0;
    let mut audio_anchor_hns: Option<i64> = None;
    let mut write_error: Option<String> = None;
    let mut video_closed = false;

    loop {
        let mut did_work = false;

        // Drain available video frames.
        while write_error.is_none() && !video_closed {
            match video_rx.try_recv() {
                Ok(frame) => {
                    did_work = true;
                    let origin = *start_instant.get_or_insert(frame.captured_at);
                    let raw_pts = elapsed_hns(origin, frame.captured_at);
                    let pts = match last_video_pts {
                        Some(prev) if raw_pts <= prev => prev + 10_000,
                        _ => raw_pts,
                    };
                    if let Err(err) = rgb24_to_nv12(
                        frame.width,
                        frame.height,
                        &frame.rgb,
                        even_w,
                        even_h,
                        &mut nv12_buf,
                    ) {
                        log::debug!("skipping mismatched video frame during recording: {err}");
                        continue;
                    }
                    if let Err(err) =
                        write_mf_sample(&writer, video_stream, &nv12_buf, pts, nominal_frame_hns)
                    {
                        write_error = Some(err);
                        break;
                    }
                    last_video_pts = Some(pts);
                    video_frames_written += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    video_closed = true;
                    break;
                }
            }
        }

        // Drain available 48 kHz stereo PCM audio chunks.
        if let (Some(audio_stream_idx), Some(rx)) = (audio_stream, audio_rx.as_ref()) {
            let mut audio_disconnected = false;
            while write_error.is_none() {
                match rx.try_recv() {
                    Ok(chunk) => {
                        did_work = true;
                        let Some(origin) = start_instant else {
                            // Wait for the first video frame so A/V start cleanly together at t=0.
                            continue;
                        };
                        let stereo_frames = (chunk.samples.len() / 2) as u64;
                        if stereo_frames == 0 {
                            continue;
                        }
                        let anchor = *audio_anchor_hns
                            .get_or_insert_with(|| elapsed_hns(origin, chunk.captured_at));
                        let pts = anchor
                            + ((audio_frames_written as i128 * i128::from(HNS_PER_SECOND))
                                / i128::from(RECORDING_AUDIO_SAMPLE_RATE))
                                as i64;
                        let dur = ((stereo_frames as i128 * i128::from(HNS_PER_SECOND))
                            / i128::from(RECORDING_AUDIO_SAMPLE_RATE))
                            as i64;

                        // Convert `&[i16]` to little-endian byte slice for Media Foundation buffer.
                        let mut pcm_bytes = Vec::with_capacity(chunk.samples.len() * 2);
                        for sample in &chunk.samples {
                            pcm_bytes.extend_from_slice(&sample.to_le_bytes());
                        }
                        if let Err(err) =
                            write_mf_sample(&writer, audio_stream_idx, &pcm_bytes, pts, dur)
                        {
                            write_error = Some(err);
                            break;
                        }
                        audio_frames_written += stereo_frames;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        audio_disconnected = true;
                        break;
                    }
                }
            }
            if audio_disconnected {
                audio_rx = None;
            }
        }

        if write_error.is_some() || stop_flag.load(Ordering::Acquire) || video_closed {
            break;
        }

        if !did_work {
            // Brief wait for the next video frame (keeping audio responsive within ~10 ms).
            match video_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(frame) => {
                    let origin = *start_instant.get_or_insert(frame.captured_at);
                    let raw_pts = elapsed_hns(origin, frame.captured_at);
                    let pts = match last_video_pts {
                        Some(prev) if raw_pts <= prev => prev + 10_000,
                        _ => raw_pts,
                    };
                    if rgb24_to_nv12(
                        frame.width,
                        frame.height,
                        &frame.rgb,
                        even_w,
                        even_h,
                        &mut nv12_buf,
                    )
                    .is_ok()
                    {
                        if let Err(err) = write_mf_sample(
                            &writer,
                            video_stream,
                            &nv12_buf,
                            pts,
                            nominal_frame_hns,
                        ) {
                            write_error = Some(err);
                            break;
                        }
                        last_video_pts = Some(pts);
                        video_frames_written += 1;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    let finalize_result = if video_frames_written == 0 {
        Err(write_error.unwrap_or_else(|| "no video frames were captured".to_string()))
    } else {
        let mf_res = unsafe { writer.Finalize() }
            .map_err(|err| format!("failed to finalize MP4 file: {err}"));
        match (write_error, mf_res) {
            (Some(err), _) => Err(err),
            (None, Err(err)) => Err(err),
            (None, Ok(())) => Ok(()),
        }
    };
    // Drop the sink writer before inspecting or removing the output file.
    drop(writer);

    bus.push(PlatformEvent::RecordingChanged {
        active: false,
        format: None,
        with_audio: false,
        error: None,
    });

    match finalize_result {
        Ok(()) => {
            let duration_secs = start_instant
                .map(|start| start.elapsed().as_secs())
                .unwrap_or(0);
            let bytes = std::fs::metadata(&output_path)
                .map(|m| m.len())
                .unwrap_or(0);
            log::info!(
                "desktop MP4 recording finalized: {} ({video_frames_written} video frames, {bytes} bytes)",
                output_path.display()
            );
            bus.push(PlatformEvent::RecordingFinished(Ok(RecordingOutcome {
                path: output_path.display().to_string(),
                duration_secs,
                bytes,
            })));
        }
        Err(message) => {
            let _ = std::fs::remove_file(&output_path);
            log::warn!("desktop recording failed: {message}");
            bus.push(PlatformEvent::RecordingFinished(Err(message)));
        }
    }
}

fn create_sink_writer(
    output_path: &std::path::Path,
    width: u32,
    height: u32,
    fps: u32,
    want_audio: bool,
    bus: &EventBus,
) -> Result<(IMFSinkWriter, u32, Option<u32>), String> {
    let mut attrs_opt: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attrs_opt, 3) }
        .map_err(|err| format!("MFCreateAttributes failed: {err}"))?;
    let attrs = attrs_opt.ok_or_else(|| "MFCreateAttributes returned null".to_string())?;
    unsafe {
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        let _ = attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
        let _ = attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4);
    }

    let wide_path: Vec<u16> = OsStr::new(output_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let writer =
        unsafe { MFCreateSinkWriterFromURL(PCWSTR(wide_path.as_ptr()), None, Some(&attrs)) }
            .map_err(|err| {
                format!(
                    "cannot create MP4 writer for {}: {err}",
                    output_path.display()
                )
            })?;

    // Configure H.264 output video stream.
    let out_video: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("MFCreateMediaType (video out) failed: {err}"))?;
    unsafe {
        out_video
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("video major type: {e}"))?;
        out_video
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|e| format!("video subtype H264: {e}"))?;
        out_video
            .SetUINT32(&MF_MT_AVG_BITRATE, video_bitrate(width, height, fps))
            .map_err(|e| format!("video bitrate: {e}"))?;
        out_video
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| format!("video interlace: {e}"))?;
        out_video
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
            .map_err(|e| format!("video frame size: {e}"))?;
        out_video
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(|e| format!("video frame rate: {e}"))?;
        out_video
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(|e| format!("video pixel aspect: {e}"))?;
    }
    let video_stream = unsafe { writer.AddStream(&out_video) }
        .map_err(|err| format!("AddStream(H.264) failed: {err}"))?;

    // Configure NV12 input video stream.
    let in_video: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("MFCreateMediaType (video in) failed: {err}"))?;
    unsafe {
        in_video
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("video in major type: {e}"))?;
        in_video
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
            .map_err(|e| format!("video in subtype NV12: {e}"))?;
        in_video
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| format!("video in interlace: {e}"))?;
        in_video
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(width, height))
            .map_err(|e| format!("video in frame size: {e}"))?;
        in_video
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(|e| format!("video in frame rate: {e}"))?;
        in_video
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(|e| format!("video in pixel aspect: {e}"))?;
        in_video
            .SetUINT32(&MF_MT_DEFAULT_STRIDE, width)
            .map_err(|e| format!("video in stride: {e}"))?;
        writer
            .SetInputMediaType(video_stream, &in_video, None)
            .map_err(|err| format!("SetInputMediaType(NV12) failed: {err}"))?;
    }

    // Optional AAC audio stream (falls back to video-only if AAC MFT is unavailable).
    let audio_stream = if want_audio {
        match configure_aac_audio_stream(&writer) {
            Ok(idx) => Some(idx),
            Err(err) => {
                log::warn!("AAC audio stream setup failed, recording video only: {err}");
                bus.push(PlatformEvent::Notice {
                    tone: Tone::Warning,
                    text: format!("AAC audio encoder unavailable ({err}); recording video only"),
                });
                None
            }
        }
    } else {
        None
    };

    unsafe { writer.BeginWriting() }
        .map_err(|err| format!("IMFSinkWriter::BeginWriting failed: {err}"))?;

    Ok((writer, video_stream, audio_stream))
}

fn configure_aac_audio_stream(writer: &IMFSinkWriter) -> Result<u32, String> {
    let out_audio: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("MFCreateMediaType (audio out) failed: {err}"))?;
    unsafe {
        out_audio
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| format!("audio major type: {e}"))?;
        out_audio
            .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
            .map_err(|e| format!("audio subtype AAC: {e}"))?;
        out_audio
            .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, AUDIO_BITS_PER_SAMPLE)
            .map_err(|e| format!("audio bits: {e}"))?;
        out_audio
            .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RECORDING_AUDIO_SAMPLE_RATE)
            .map_err(|e| format!("audio sample rate: {e}"))?;
        out_audio
            .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, AUDIO_CHANNELS)
            .map_err(|e| format!("audio channels: {e}"))?;
        out_audio
            .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)
            .map_err(|e| format!("audio bitrate: {e}"))?;
        let _ = out_audio.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0);
        let _ = out_audio.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29);
    }
    let stream_idx = unsafe { writer.AddStream(&out_audio) }
        .map_err(|err| format!("AddStream(AAC) failed: {err}"))?;

    let in_audio: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("MFCreateMediaType (audio in) failed: {err}"))?;
    unsafe {
        in_audio
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| format!("audio in major type: {e}"))?;
        in_audio
            .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
            .map_err(|e| format!("audio in subtype PCM: {e}"))?;
        in_audio
            .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, AUDIO_BITS_PER_SAMPLE)
            .map_err(|e| format!("audio in bits: {e}"))?;
        in_audio
            .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RECORDING_AUDIO_SAMPLE_RATE)
            .map_err(|e| format!("audio in sample rate: {e}"))?;
        in_audio
            .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, AUDIO_CHANNELS)
            .map_err(|e| format!("audio in channels: {e}"))?;
        in_audio
            .SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, AUDIO_BLOCK_ALIGN)
            .map_err(|e| format!("audio in block align: {e}"))?;
        in_audio
            .SetUINT32(
                &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                RECORDING_AUDIO_SAMPLE_RATE * AUDIO_BLOCK_ALIGN,
            )
            .map_err(|e| format!("audio in avg bytes: {e}"))?;
        writer
            .SetInputMediaType(stream_idx, &in_audio, None)
            .map_err(|err| format!("SetInputMediaType(PCM) failed: {err}"))?;
    }
    Ok(stream_idx)
}

fn write_mf_sample(
    writer: &IMFSinkWriter,
    stream_index: u32,
    bytes: &[u8],
    sample_time_hns: i64,
    duration_hns: i64,
) -> Result<(), String> {
    let len = u32::try_from(bytes.len()).map_err(|_| "media sample too large".to_string())?;
    let buffer: IMFMediaBuffer = unsafe { MFCreateMemoryBuffer(len) }
        .map_err(|err| format!("MFCreateMemoryBuffer failed: {err}"))?;
    unsafe {
        let mut dst = ptr::null_mut();
        buffer
            .Lock(&mut dst, None, None)
            .map_err(|err| format!("IMFMediaBuffer::Lock failed: {err}"))?;
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        let _ = buffer.Unlock();
        buffer
            .SetCurrentLength(len)
            .map_err(|err| format!("IMFMediaBuffer::SetCurrentLength failed: {err}"))?;
    }
    let sample: IMFSample =
        unsafe { MFCreateSample() }.map_err(|err| format!("MFCreateSample failed: {err}"))?;
    unsafe {
        sample
            .AddBuffer(&buffer)
            .map_err(|err| format!("IMFSample::AddBuffer failed: {err}"))?;
        sample
            .SetSampleTime(sample_time_hns)
            .map_err(|err| format!("IMFSample::SetSampleTime failed: {err}"))?;
        sample
            .SetSampleDuration(duration_hns)
            .map_err(|err| format!("IMFSample::SetSampleDuration failed: {err}"))?;
        writer
            .WriteSample(stream_index, &sample)
            .map_err(|err| format!("IMFSinkWriter::WriteSample failed: {err}"))?;
    }
    Ok(())
}

fn elapsed_hns(start: Instant, now: Instant) -> i64 {
    let nanos = now.saturating_duration_since(start).as_nanos();
    (nanos / 100).min(i64::MAX as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_dimensions_truncates_odd_values() {
        assert_eq!(even_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(even_dimensions(1366, 768), (1366, 768));
        assert_eq!(even_dimensions(1365, 767), (1364, 766));
    }

    #[test]
    fn rgb24_to_nv12_converts_black_and_white_accurately() {
        let black = vec![0u8; 4 * 4 * 3];
        let mut nv12 = Vec::new();
        rgb24_to_nv12(4, 4, &black, 4, 4, &mut nv12).expect("black");
        assert_eq!(nv12.len(), 4 * 4 * 3 / 2);
        assert!(nv12[..16].iter().all(|&y| y == 16));
        assert!(nv12[16..].iter().all(|&uv| uv == 128));

        let white = vec![255u8; 4 * 4 * 3];
        rgb24_to_nv12(4, 4, &white, 4, 4, &mut nv12).expect("white");
        assert!(nv12[..16].iter().all(|&y| y == 235));
        assert!(nv12[16..].iter().all(|&uv| uv == 128));
    }

    #[test]
    fn rgb24_to_nv12_crops_odd_source_cleanly() {
        let rgb = vec![128u8; 5 * 5 * 3];
        let mut nv12 = Vec::new();
        rgb24_to_nv12(5, 5, &rgb, 4, 4, &mut nv12).expect("cropped");
        assert_eq!(nv12.len(), 24);
    }
}
