//! Native Windows WASAPI capture-card audio monitoring (`IAudioCaptureClient` -> resampler/ring
//! -> `IAudioRenderClient`).
//!
//! Passing each endpoint's exact `GetMixFormat()` `WAVEFORMATEX` directly to shared-mode
//! `IAudioClient::Initialize` preserves the endpoint's `dwChannelMask` and subformat, avoiding
//! `AUDCLNT_E_UNSUPPORTED_FORMAT` (`0x88890008`) on USB capture cards such as MS2109.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use kvm_ui::{AudioDevice, PlatformEvent};
use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, PROPERTYKEY, RPC_E_CHANGED_MODE, WAIT_OBJECT_0,
};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_DEVICE_IN_USE,
    AUDCLNT_E_ENDPOINT_CREATE_FAILED, AUDCLNT_E_SERVICE_NOT_RUNNING, AUDCLNT_E_UNSUPPORTED_FORMAT,
    AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::System::Variant::VT_LPWSTR;

use crate::bus::EventBus;

/// Keywords commonly used by USB HDMI capture cards (MS2109 / MacroSilicon / UVC capture dongles)
/// on both English and Chinese Windows.
const CAPTURE_AUDIO_HINTS: &[&str] = &[
    "ms2109",
    "usb digital audio",
    "digital audio interface",
    "数字音频接口",
    "hdmi",
    "capture",
    "macrosilicon",
    "usb audio",
];

/// Generic tokens ignored when matching audio input names against the active video device name.
const GENERIC_DEVICE_TOKENS: &[&str] = &[
    "usb",
    "video",
    "audio",
    "device",
    "camera",
    "webcam",
    "microphone",
    "mic",
    "digital",
    "interface",
    "input",
    "line",
    "hd",
    "pro",
];

/// Desktop audio input device entry mapping UI `index: u32` to a stable WASAPI endpoint ID and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopAudioEntry {
    pub index: u32,
    pub id: String,
    pub name: String,
}

impl DesktopAudioEntry {
    pub fn to_ui(&self) -> AudioDevice {
        AudioDevice::new(self.index, self.name.clone())
    }
}

/// Selects the best audio input device:
/// 1. Explicit user-selected `preferred_index` if still present;
/// 2. Device sharing a distinctive brand/model token with `active_video_name`;
/// 3. Heuristic match on capture card audio names (`USB Digital Audio`, `MS2109`, `数字音频接口`, etc.);
/// 4. First available audio input device.
pub fn choose_audio_device<'a>(
    devices: &'a [DesktopAudioEntry],
    preferred_index: Option<u32>,
    active_video_name: Option<&str>,
) -> Option<&'a DesktopAudioEntry> {
    if let Some(index) = preferred_index {
        if let Some(found) = devices.iter().find(|d| d.index == index) {
            return Some(found);
        }
    }
    if let Some(video_name) = active_video_name {
        let tokens = distinctive_tokens(video_name);
        if !tokens.is_empty() {
            if let Some(found) = devices.iter().find(|d| {
                let lower = d.name.to_ascii_lowercase();
                tokens.iter().any(|token| lower.contains(token))
            }) {
                return Some(found);
            }
        }
    }
    if let Some(found) = devices.iter().find(|d| {
        let lower = d.name.to_ascii_lowercase();
        CAPTURE_AUDIO_HINTS
            .iter()
            .any(|hint| lower.contains(hint) || d.name.contains(hint))
    }) {
        return Some(found);
    }
    devices.first()
}

fn distinctive_tokens(name: &str) -> Vec<String> {
    name.split(|ch: char| !ch.is_alphanumeric())
        .map(|part| part.to_ascii_lowercase())
        .filter(|token| token.len() >= 3 && !GENERIC_DEVICE_TOKENS.contains(&token.as_str()))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    F32,
    F64,
    I16,
    I24Packed,
    I24In32,
    I32,
    U8,
}

impl SampleKind {
    const fn bytes_per_sample(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::I16 => 2,
            Self::I24Packed => 3,
            Self::F32 | Self::I24In32 | Self::I32 => 4,
            Self::F64 => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PcmSpec {
    sample_rate: u32,
    channels: usize,
    block_align: usize,
    kind: SampleKind,
}

impl PcmSpec {
    /// Decodes one interleaved input frame into normalized stereo `[L, R]` in `-1.0..=1.0`.
    fn decode_frame_to_stereo(&self, frame_bytes: &[u8]) -> [f32; 2] {
        let bps = self.kind.bytes_per_sample();
        if self.channels == 0 || frame_bytes.len() < bps {
            return [0.0, 0.0];
        }
        let left = decode_sample(self.kind, &frame_bytes[..bps]);
        if self.channels == 1 || frame_bytes.len() < bps * 2 {
            [left, left]
        } else {
            let right = decode_sample(self.kind, &frame_bytes[bps..bps * 2]);
            [left, right]
        }
    }

    /// Encodes one normalized stereo `[L, R]` frame with `gain` into an interleaved output frame.
    fn encode_stereo_to_frame(&self, dst: &mut [u8], stereo: [f32; 2], gain: f32) {
        let bps = self.kind.bytes_per_sample();
        if self.channels == 0 || dst.len() < bps {
            return;
        }
        let left = (stereo[0] * gain).clamp(-1.0, 1.0);
        let right = (stereo[1] * gain).clamp(-1.0, 1.0);
        if self.channels == 1 {
            encode_sample(self.kind, &mut dst[..bps], (left + right) * 0.5);
            return;
        }
        encode_sample(self.kind, &mut dst[..bps], left);
        if dst.len() >= bps * 2 {
            encode_sample(self.kind, &mut dst[bps..bps * 2], right);
        }
        for ch in 2..self.channels {
            let start = ch * bps;
            let end = start + bps;
            if end <= dst.len() {
                encode_sample(self.kind, &mut dst[start..end], 0.0);
            }
        }
    }
}

fn decode_sample(kind: SampleKind, bytes: &[u8]) -> f32 {
    match kind {
        SampleKind::F32 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        SampleKind::F64 => f64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]) as f32,
        SampleKind::I16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
        SampleKind::I24Packed => {
            let raw =
                ((bytes[2] as i8 as i32) << 16) | (i32::from(bytes[1]) << 8) | i32::from(bytes[0]);
            raw as f32 / 8_388_608.0
        }
        SampleKind::I24In32 | SampleKind::I32 => {
            let raw = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (f64::from(raw) / 2_147_483_648.0) as f32
        }
        SampleKind::U8 => (f32::from(bytes[0]) - 128.0) / 128.0,
    }
}

fn encode_sample(kind: SampleKind, dst: &mut [u8], value: f32) {
    let clamped = value.clamp(-1.0, 1.0);
    match kind {
        SampleKind::F32 => dst.copy_from_slice(&clamped.to_le_bytes()),
        SampleKind::F64 => dst.copy_from_slice(&f64::from(clamped).to_le_bytes()),
        SampleKind::I16 => {
            let sample = (clamped * 32767.0).round() as i16;
            dst.copy_from_slice(&sample.to_le_bytes());
        }
        SampleKind::I24Packed => {
            let sample = (clamped * 8_388_607.0).round() as i32;
            let bytes = sample.to_le_bytes();
            dst[0] = bytes[0];
            dst[1] = bytes[1];
            dst[2] = bytes[2];
        }
        SampleKind::I24In32 => {
            let sample = ((f64::from(clamped) * 8_388_607.0).round() as i32) << 8;
            dst.copy_from_slice(&sample.to_le_bytes());
        }
        SampleKind::I32 => {
            let sample = (f64::from(clamped) * 2_147_483_647.0).round() as i32;
            dst.copy_from_slice(&sample.to_le_bytes());
        }
        SampleKind::U8 => {
            dst[0] = ((clamped * 127.0) + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Drift-bounded stereo ring buffer with pre-buffering so startup jitter never crackles.
struct AudioRing {
    buffer: Vec<[f32; 2]>,
    read_pos: usize,
    write_pos: usize,
    len: usize,
    prebuffer_frames: usize,
    target_frames: usize,
    primed: bool,
}

impl AudioRing {
    fn new(output_sample_rate: u32) -> Self {
        let rate = output_sample_rate.max(8_000) as usize;
        // ~120 ms ceiling, ~40 ms trim target on overflow, ~20 ms pre-buffer on startup/underrun.
        let capacity = (rate * 120 / 1000).max(1024);
        let target_frames = (rate * 40 / 1000).clamp(256, capacity / 2);
        let prebuffer_frames = (rate * 20 / 1000).clamp(128, target_frames);
        Self {
            buffer: vec![[0.0; 2]; capacity],
            read_pos: 0,
            write_pos: 0,
            len: 0,
            prebuffer_frames,
            target_frames,
            primed: false,
        }
    }

    #[cfg(test)]
    fn capacity(&self) -> usize {
        self.buffer.len()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.len
    }

    fn push_frame(&mut self, frame: [f32; 2]) {
        let cap = self.buffer.len();
        if self.len >= cap {
            // Producer outran consumer (clock drift): drop oldest frames down to target latency.
            let drop_count = self.len.saturating_sub(self.target_frames).max(1);
            self.read_pos = (self.read_pos + drop_count) % cap;
            self.len -= drop_count;
        }
        self.buffer[self.write_pos] = frame;
        self.write_pos = (self.write_pos + 1) % cap;
        self.len += 1;
        if !self.primed && self.len >= self.prebuffer_frames {
            self.primed = true;
        }
    }

    fn pop_frame(&mut self) -> [f32; 2] {
        if !self.primed || self.len == 0 {
            self.primed = false;
            return [0.0, 0.0];
        }
        let frame = self.buffer[self.read_pos];
        self.read_pos = (self.read_pos + 1) % self.buffer.len();
        self.len -= 1;
        frame
    }
}

/// Stateful linear stereo resampler bridging mismatched capture and render sample rates.
struct LinearResampler {
    in_rate: u32,
    out_rate: u32,
    step: f64,
    phase: f64,
    prev: [f32; 2],
    has_prev: bool,
}

impl LinearResampler {
    fn new(in_rate: u32, out_rate: u32) -> Self {
        let in_rate = in_rate.max(1);
        let out_rate = out_rate.max(1);
        Self {
            in_rate,
            out_rate,
            step: f64::from(in_rate) / f64::from(out_rate),
            phase: 0.0,
            prev: [0.0, 0.0],
            has_prev: false,
        }
    }

    fn push_frame(&mut self, frame: [f32; 2], mut emit: impl FnMut([f32; 2])) {
        if self.in_rate == self.out_rate {
            emit(frame);
            return;
        }
        if !self.has_prev {
            self.prev = frame;
            self.has_prev = true;
            emit(frame);
            self.phase = self.step;
            return;
        }
        while self.phase <= 1.0 {
            let t = self.phase as f32;
            let inv = 1.0 - t;
            emit([
                self.prev[0] * inv + frame[0] * t,
                self.prev[1] * inv + frame[1] * t,
            ]);
            self.phase += self.step;
        }
        self.phase -= 1.0;
        self.prev = frame;
    }
}

/// Sample rate (Hz) delivered on the recording audio tap (matches Media Foundation AAC encoder).
pub const RECORDING_AUDIO_SAMPLE_RATE: u32 = 48_000;

/// Interleaved stereo 16-bit PCM chunk at [`RECORDING_AUDIO_SAMPLE_RATE`] tapped for recording.
pub struct RecordedAudioChunk {
    pub samples: Vec<i16>,
    pub captured_at: Instant,
}

pub(crate) enum AudioCommand {
    RefreshDevices,
    SetMonitor {
        enabled: bool,
        device_index: Option<u32>,
        volume: f32,
        active_video_name: Option<String>,
    },
    SetRecordingTap {
        sink: Option<SyncSender<RecordedAudioChunk>>,
        device_index: Option<u32>,
        active_video_name: Option<String>,
        ready_tx: Option<mpsc::Sender<Result<(), String>>>,
    },
    StreamError {
        generation: u64,
        message: String,
    },
    Shutdown,
}

pub struct AudioService {
    sender: Option<SyncSender<AudioCommand>>,
    handle: Option<JoinHandle<()>>,
}

impl AudioService {
    pub fn spawn(bus: EventBus) -> Self {
        let (sender, receiver) = sync_channel::<AudioCommand>(32);
        let worker_sender = sender.clone();
        let handle = std::thread::Builder::new()
            .name("kvm-audio".to_string())
            .spawn(move || worker(receiver, worker_sender, bus))
            .expect("spawn audio worker");
        Self {
            sender: Some(sender),
            handle: Some(handle),
        }
    }

    pub fn try_send(&self, command: AudioCommand) {
        let Some(sender) = &self.sender else {
            return;
        };
        if let Err(error) = sender.try_send(command) {
            log::warn!("audio command dropped: {error}");
        }
    }

    pub(crate) fn clone_sender(&self) -> Option<SyncSender<AudioCommand>> {
        self.sender.clone()
    }

    pub fn shutdown(&mut self) {
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(AudioCommand::Shutdown);
        }
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AudioService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// RAII COM initializer for a worker thread.
struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        // SAFETY: `CoInitializeEx` initializes COM for the current thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // Thread already initialized COM in another apartment; keep using it without uninit.
            Ok(Self { uninit: false })
        } else {
            Err(format!("COM initialization failed: {hr}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: paired with a successful `CoInitializeEx` on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// RAII wrapper around a Win32 event `HANDLE`.
struct EventHandle(HANDLE);

// Win32 event HANDLEs are thread-safe kernel synchronization primitives.
unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}

impl EventHandle {
    fn create() -> Result<Self, String> {
        // SAFETY: creating an unnamed auto-reset event with default security attributes.
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|err| format!("CreateEventW failed: {err}"))?;
        Ok(Self(handle))
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a valid event handle owned by `Self`.
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is owned exclusively by `Self` and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Frees a `CoTaskMemAlloc`-allocated buffer (`WAVEFORMATEX*`, `PWSTR`, etc.) on drop.
struct CoTaskMemGuard<T>(*mut T);

impl<T> Drop for CoTaskMemGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was allocated by COM (`GetMixFormat`, `GetId`, etc.).
            unsafe {
                CoTaskMemFree(Some(self.0.cast()));
            }
        }
    }
}

type RecordTap = Arc<Mutex<Option<SyncSender<RecordedAudioChunk>>>>;

struct ActiveMonitor {
    device_id: String,
    device_name: String,
    has_render: bool,
    render_enabled: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
    stop_event: Arc<EventHandle>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveMonitor {
    fn stop(mut self) {
        self.stop_event.signal();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ActiveMonitor {
    fn drop(&mut self) {
        self.stop_event.signal();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn worker(receiver: Receiver<AudioCommand>, self_sender: SyncSender<AudioCommand>, bus: EventBus) {
    let _com = match ComGuard::init() {
        Ok(guard) => Some(guard),
        Err(message) => {
            log::warn!("audio worker COM init failed: {message}");
            None
        }
    };
    let mut cached_entries: Vec<DesktopAudioEntry> = Vec::new();
    let mut active: Option<ActiveMonitor> = None;
    let mut generation: u64 = 0;
    let mut monitoring_wanted = false;
    let record_tap: RecordTap = Arc::new(Mutex::new(None));

    while let Ok(command) = receiver.recv() {
        match command {
            AudioCommand::RefreshDevices => match enumerate_input_devices() {
                Ok(list) => {
                    cached_entries = list;
                    let ui_list = cached_entries
                        .iter()
                        .map(DesktopAudioEntry::to_ui)
                        .collect();
                    bus.push(PlatformEvent::AudioDevices(ui_list));
                }
                Err(message) => {
                    log::warn!("WASAPI audio device enumeration failed: {message}");
                    bus.push(PlatformEvent::AudioDevices(Vec::new()));
                }
            },
            AudioCommand::SetMonitor {
                enabled,
                device_index,
                volume,
                active_video_name,
            } => {
                let volume = volume.clamp(0.0, 1.0);
                if !enabled {
                    let was_monitoring = monitoring_wanted;
                    monitoring_wanted = false;
                    let tap_active = record_tap
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some();
                    if tap_active {
                        if let Some(monitor) = active.as_ref() {
                            monitor.render_enabled.store(false, Ordering::Relaxed);
                        }
                        if was_monitoring {
                            log::info!(
                                "desktop audio monitoring muted (recording tap stays active)"
                            );
                            bus.push(PlatformEvent::AudioChanged {
                                active: false,
                                device: None,
                                error: None,
                            });
                        }
                    } else {
                        generation = generation.wrapping_add(1);
                        if let Some(monitor) = active.take() {
                            monitor.stop();
                            log::info!("desktop audio monitoring stopped");
                            if was_monitoring {
                                bus.push(PlatformEvent::AudioChanged {
                                    active: false,
                                    device: None,
                                    error: None,
                                });
                            }
                        }
                    }
                    continue;
                }

                let was_monitoring = monitoring_wanted;
                monitoring_wanted = true;

                // Fast path: already running with render on the exact same device -> update gain/unmute.
                if let Some(monitor) = active.as_ref() {
                    let desired = choose_audio_device(
                        &cached_entries,
                        device_index,
                        active_video_name.as_deref(),
                    );
                    if monitor.has_render && desired.is_some_and(|d| d.id == monitor.device_id) {
                        monitor.gain_bits.store(volume.to_bits(), Ordering::Relaxed);
                        monitor.render_enabled.store(true, Ordering::Relaxed);
                        if !was_monitoring {
                            bus.push(PlatformEvent::AudioChanged {
                                active: true,
                                device: Some(monitor.device_name.clone()),
                                error: None,
                            });
                        }
                        continue;
                    }
                }

                generation = generation.wrapping_add(1);
                if let Some(previous) = active.take() {
                    previous.stop();
                }

                let enumerated = match enumerate_input_devices() {
                    Ok(list) => list,
                    Err(message) => {
                        monitoring_wanted = false;
                        bus.push(PlatformEvent::AudioChanged {
                            active: false,
                            device: None,
                            error: Some(message),
                        });
                        continue;
                    }
                };
                cached_entries = enumerated;
                let ui_list = cached_entries
                    .iter()
                    .map(DesktopAudioEntry::to_ui)
                    .collect();
                bus.push(PlatformEvent::AudioDevices(ui_list));

                let Some(chosen) = choose_audio_device(
                    &cached_entries,
                    device_index,
                    active_video_name.as_deref(),
                )
                .cloned() else {
                    monitoring_wanted = false;
                    bus.push(PlatformEvent::AudioChanged {
                        active: false,
                        device: None,
                        error: Some("No audio input device found".to_string()),
                    });
                    continue;
                };

                match spawn_wasapi_pump(
                    &chosen,
                    volume,
                    true,
                    Arc::clone(&record_tap),
                    generation,
                    self_sender.clone(),
                ) {
                    Ok(monitor) => {
                        log::info!("desktop audio monitoring started: {}", chosen.name);
                        active = Some(monitor);
                        bus.push(PlatformEvent::AudioChanged {
                            active: true,
                            device: Some(chosen.name),
                            error: None,
                        });
                    }
                    Err(message) => {
                        monitoring_wanted = false;
                        log::warn!("failed to start WASAPI audio monitoring: {message}");
                        bus.push(PlatformEvent::AudioChanged {
                            active: false,
                            device: None,
                            error: Some(message),
                        });
                    }
                }
            }
            AudioCommand::SetRecordingTap {
                sink,
                device_index,
                active_video_name,
                ready_tx,
            } => {
                if let Some(tx) = sink {
                    *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
                    // Reuse existing active capture pump if one is already running.
                    if active.is_some() {
                        if let Some(reply) = ready_tx {
                            let _ = reply.send(Ok(()));
                        }
                        continue;
                    }

                    let enumerated = match enumerate_input_devices() {
                        Ok(list) => list,
                        Err(message) => {
                            *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            if let Some(reply) = ready_tx {
                                let _ = reply.send(Err(message));
                            }
                            continue;
                        }
                    };
                    cached_entries = enumerated;
                    let ui_list = cached_entries
                        .iter()
                        .map(DesktopAudioEntry::to_ui)
                        .collect();
                    bus.push(PlatformEvent::AudioDevices(ui_list));

                    let Some(chosen) = choose_audio_device(
                        &cached_entries,
                        device_index,
                        active_video_name.as_deref(),
                    )
                    .cloned() else {
                        *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        if let Some(reply) = ready_tx {
                            let _ = reply.send(Err("No audio input device found".to_string()));
                        }
                        continue;
                    };

                    generation = generation.wrapping_add(1);
                    match spawn_wasapi_pump(
                        &chosen,
                        0.0,
                        false,
                        Arc::clone(&record_tap),
                        generation,
                        self_sender.clone(),
                    ) {
                        Ok(monitor) => {
                            log::info!(
                                "desktop capture-only audio started for recording: {}",
                                chosen.name
                            );
                            active = Some(monitor);
                            if let Some(reply) = ready_tx {
                                let _ = reply.send(Ok(()));
                            }
                        }
                        Err(message) => {
                            *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            if let Some(reply) = ready_tx {
                                let _ = reply.send(Err(message));
                            }
                        }
                    }
                } else {
                    *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    if !monitoring_wanted {
                        generation = generation.wrapping_add(1);
                        if let Some(monitor) = active.take() {
                            monitor.stop();
                            log::info!("desktop capture-only recording audio stopped");
                        }
                    }
                    if let Some(reply) = ready_tx {
                        let _ = reply.send(Ok(()));
                    }
                }
            }
            AudioCommand::StreamError {
                generation: err_gen,
                message,
            } => {
                if err_gen != generation || active.is_none() {
                    continue;
                }
                generation = generation.wrapping_add(1);
                if let Some(dead) = active.take() {
                    dead.stop();
                }
                *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let was_monitoring = monitoring_wanted;
                monitoring_wanted = false;
                log::warn!("desktop audio stream error: {message}");
                if was_monitoring {
                    bus.push(PlatformEvent::AudioChanged {
                        active: false,
                        device: None,
                        error: Some(message),
                    });
                }
            }
            AudioCommand::Shutdown => {
                *record_tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Some(monitor) = active.take() {
                    monitor.stop();
                }
                break;
            }
        }
    }
}

fn create_enumerator() -> Result<IMMDeviceEnumerator, String> {
    // SAFETY: COM is initialized on the calling thread.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|err| format_wasapi_error("Failed to create MMDeviceEnumerator", &err))
}

fn enumerate_input_devices() -> Result<Vec<DesktopAudioEntry>, String> {
    let enumerator = create_enumerator()?;
    // SAFETY: `enumerator` is a valid COM object on an initialized thread.
    let collection = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
        .map_err(|err| format_wasapi_error("WASAPI input enumeration failed", &err))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|err| format_wasapi_error("Failed to read audio endpoint count", &err))?;

    let mut entries = Vec::with_capacity(count as usize);
    for index in 0..count {
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        let Ok(id) = device_id_string(&device) else {
            continue;
        };
        let name = device_friendly_name(&device)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("Audio Input #{}", index + 1));
        entries.push(DesktopAudioEntry { index, id, name });
    }
    Ok(entries)
}

fn device_id_string(device: &IMMDevice) -> Result<String, String> {
    // SAFETY: `GetId` returns a `CoTaskMemAlloc`-allocated null-terminated UTF-16 string.
    let raw: PWSTR = unsafe { device.GetId() }
        .map_err(|err| format_wasapi_error("Failed to get audio device ID", &err))?;
    let _guard = CoTaskMemGuard(raw.0);
    // SAFETY: `raw` is null-terminated and valid until `_guard` drops.
    Ok(unsafe { pwstr_to_string(raw.0) })
}

fn device_friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: opens read-only property store and reads `DEVPKEY_Device_FriendlyName`.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let key = PROPERTYKEY {
            fmtid: DEVPKEY_Device_FriendlyName.fmtid,
            pid: DEVPKEY_Device_FriendlyName.pid,
        };
        let mut prop = store.GetValue(&key).ok()?;
        let result = if prop.Anonymous.Anonymous.vt == VT_LPWSTR {
            let ptr = prop.Anonymous.Anonymous.Anonymous.pwszVal.0;
            if ptr.is_null() {
                None
            } else {
                Some(pwstr_to_string(ptr))
            }
        } else {
            None
        };
        let _ = PropVariantClear(&mut prop);
        result
    }
}

unsafe fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < 32_768 && *ptr.add(len) != 0 {
        len += 1;
    }
    OsString::from_wide(slice::from_raw_parts(ptr, len))
        .to_string_lossy()
        .into_owned()
}

fn parse_waveformatex(ptr: *const WAVEFORMATEX) -> Result<PcmSpec, String> {
    if ptr.is_null() {
        return Err("WASAPI returned a null mix format".to_string());
    }
    // SAFETY: pointer came from `IAudioClient::GetMixFormat`.
    let fmt = unsafe { ptr::read_unaligned(ptr) };
    let channels = usize::from(fmt.nChannels);
    let sample_rate = fmt.nSamplesPerSec;
    let block_align = usize::from(fmt.nBlockAlign);
    let bits = fmt.wBitsPerSample;
    let tag = u32::from(fmt.wFormatTag);

    let kind = match (tag, bits) {
        (WAVE_FORMAT_PCM, 8) => SampleKind::U8,
        (WAVE_FORMAT_PCM, 16) => SampleKind::I16,
        (WAVE_FORMAT_PCM, 24) => SampleKind::I24Packed,
        (WAVE_FORMAT_PCM, 32) => SampleKind::I32,
        (WAVE_FORMAT_IEEE_FLOAT, 32) => SampleKind::F32,
        (WAVE_FORMAT_IEEE_FLOAT, 64) => SampleKind::F64,
        (WAVE_FORMAT_EXTENSIBLE, _) => {
            // SAFETY: when `wFormatTag == WAVE_FORMAT_EXTENSIBLE`, `GetMixFormat` returns a full
            // `WAVEFORMATEXTENSIBLE`.
            let ext = unsafe { ptr::read_unaligned(ptr.cast::<WAVEFORMATEXTENSIBLE>()) };
            let sub = ext.SubFormat;
            let valid_bits = unsafe { ext.Samples.wValidBitsPerSample };
            if guid_eq(&sub, &KSDATAFORMAT_SUBTYPE_IEEE_FLOAT) {
                match bits {
                    32 => SampleKind::F32,
                    64 => SampleKind::F64,
                    _ => return Err(format!("Unsupported float bit depth: {bits}")),
                }
            } else if guid_eq(&sub, &KSDATAFORMAT_SUBTYPE_PCM) {
                match bits {
                    8 => SampleKind::U8,
                    16 => SampleKind::I16,
                    24 => SampleKind::I24Packed,
                    32 if valid_bits == 24 => SampleKind::I24In32,
                    32 => SampleKind::I32,
                    _ => return Err(format!("Unsupported PCM bit depth: {bits}")),
                }
            } else {
                return Err("Unsupported WASAPI audio subformat".to_string());
            }
        }
        _ => {
            return Err(format!(
                "Unsupported WASAPI format tag {tag:#06X} ({bits}-bit)"
            ))
        }
    };

    if channels == 0 || sample_rate == 0 || block_align < channels * kind.bytes_per_sample() {
        return Err(format!(
            "Invalid WASAPI format: {channels}ch @ {sample_rate}Hz, block_align={block_align}"
        ));
    }

    Ok(PcmSpec {
        sample_rate,
        channels,
        block_align,
        kind,
    })
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

fn spawn_wasapi_pump(
    chosen: &DesktopAudioEntry,
    volume: f32,
    with_render: bool,
    record_tap: RecordTap,
    generation: u64,
    err_sender: SyncSender<AudioCommand>,
) -> Result<ActiveMonitor, String> {
    let stop_event = Arc::new(EventHandle::create()?);
    let render_enabled = Arc::new(AtomicBool::new(with_render));
    let gain_bits = Arc::new(AtomicU32::new(volume.to_bits()));
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    let device_id = chosen.id.clone();
    let pump_stop = Arc::clone(&stop_event);
    let pump_render_enabled = Arc::clone(&render_enabled);
    let pump_gain = Arc::clone(&gain_bits);

    let thread = std::thread::Builder::new()
        .name("kvm-audio-pump".to_string())
        .spawn(move || {
            run_wasapi_pump(
                &device_id,
                with_render,
                pump_stop,
                pump_render_enabled,
                pump_gain,
                record_tap,
                generation,
                ready_tx,
                err_sender,
            );
        })
        .map_err(|err| format!("Failed to spawn WASAPI audio thread: {err}"))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(ActiveMonitor {
            device_id: chosen.id.clone(),
            device_name: chosen.name.clone(),
            has_render: with_render,
            render_enabled,
            gain_bits,
            stop_event,
            thread: Some(thread),
        }),
        Ok(Err(message)) => {
            stop_event.signal();
            let _ = thread.join();
            Err(message)
        }
        Err(_) => {
            stop_event.signal();
            let _ = thread.join();
            Err("Audio pump thread exited before initialization completed".to_string())
        }
    }
}

fn open_capture_device(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<IMMDevice, String> {
    let wide: Vec<u16> = OsString::from(id)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is null-terminated UTF-16 and lives across the call.
    unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
        .map_err(|err| format_wasapi_error("Failed to open capture audio device", &err))
}

struct InitializedClient {
    client: IAudioClient,
    spec: PcmSpec,
    event_driven: bool,
    exclusive: bool,
}

fn init_shared_client(
    device: &IMMDevice,
    event: &EventHandle,
    role: &str,
) -> Result<InitializedClient, (windows::core::Error, String)> {
    // SAFETY: COM is initialized on this thread.
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|err| {
        let msg = format_wasapi_error(&format!("Failed to activate {role} audio client"), &err);
        (err, msg)
    })?;
    let mix_ptr = unsafe { client.GetMixFormat() }.map_err(|err| {
        let msg = format_wasapi_error(&format!("Cannot read {role} audio format"), &err);
        (err, msg)
    })?;
    let _mix_guard = CoTaskMemGuard(mix_ptr);
    let spec = parse_waveformatex(mix_ptr).map_err(|msg| {
        (
            windows::core::Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT),
            msg,
        )
    })?;

    // Try event-driven shared mode with the exact `GetMixFormat()` pointer first.
    let event_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            mix_ptr,
            None,
        )
    };
    if event_res.is_ok() {
        unsafe { client.SetEventHandle(event.raw()) }.map_err(|err| {
            let msg = format_wasapi_error(&format!("Failed to bind {role} event"), &err);
            (err, msg)
        })?;
        return Ok(InitializedClient {
            client,
            spec,
            event_driven: true,
            exclusive: false,
        });
    }

    let first_err = event_res.unwrap_err();
    if first_err.code() == AUDCLNT_E_UNSUPPORTED_FORMAT {
        let msg = format_wasapi_error(
            &format!("Failed to initialize {role} audio client"),
            &first_err,
        );
        return Err((first_err, msg));
    }

    log::debug!(
        "WASAPI {role} event-driven shared init failed ({first_err}), retrying timer-driven shared mode"
    );
    let client2: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|err| {
        let msg = format_wasapi_error(&format!("Failed to activate {role} audio client"), &err);
        (err, msg)
    })?;
    const FALLBACK_BUFFER_HNS: i64 = 400_000;
    unsafe {
        client2.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            FALLBACK_BUFFER_HNS,
            0,
            mix_ptr,
            None,
        )
    }
    .map_err(|err| {
        let msg = format_wasapi_error(&format!("Failed to initialize {role} audio client"), &err);
        (err, msg)
    })?;

    Ok(InitializedClient {
        client: client2,
        spec,
        event_driven: false,
        exclusive: false,
    })
}

/// Exclusive-mode fallback for USB capture cards (notably MS2109) whose Windows Audio Engine
/// cached `DeviceFormat` mismatches the hardware descriptor, causing shared-mode `Initialize`
/// to fail with `AUDCLNT_E_UNSUPPORTED_FORMAT`.
fn init_exclusive_capture_fallback(
    device: &IMMDevice,
    event: &EventHandle,
) -> Result<InitializedClient, String> {
    let probe: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|err| format_wasapi_error("Failed to activate capture audio client", &err))?;

    let mut default_period = 0i64;
    let _ = unsafe { probe.GetDevicePeriod(Some(&mut default_period), None) };
    let period_hns = if default_period > 0 {
        default_period
    } else {
        100_000
    };

    const CANDIDATES: &[(u16, u32, u16)] = &[
        (2, 48_000, 16),
        (2, 44_100, 16),
        (1, 96_000, 16),
        (1, 48_000, 16),
        (1, 44_100, 16),
        (2, 96_000, 16),
        (2, 48_000, 24),
        (2, 48_000, 32),
    ];

    let mut chosen_fmt: Option<WAVEFORMATEX> = None;
    for &(channels, sample_rate, bits) in CANDIDATES {
        let bytes_per_sample = bits / 8;
        let block_align = channels * bytes_per_sample;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: u32::from(block_align) * sample_rate,
            nBlockAlign: block_align,
            wBitsPerSample: bits,
            cbSize: 0,
        };
        let hr = unsafe { probe.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &fmt, None) };
        if hr.is_ok() {
            chosen_fmt = Some(fmt);
            break;
        }
    }

    let fmt = chosen_fmt.ok_or_else(|| {
        "Capture audio device rejected both shared mode and standard exclusive PCM formats"
            .to_string()
    })?;
    let spec = parse_waveformatex(&fmt)?;

    if let Ok(client) = try_exclusive_event_init(device, &fmt, period_hns, event) {
        log::info!(
            "WASAPI capture opened in exclusive event mode: {}ch @ {}Hz ({:?})",
            spec.channels,
            spec.sample_rate,
            spec.kind
        );
        return Ok(InitializedClient {
            client,
            spec,
            event_driven: true,
            exclusive: true,
        });
    }

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|err| format_wasapi_error("Failed to activate exclusive capture client", &err))?;
    let buffer_hns = period_hns.max(200_000);
    unsafe { client.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, buffer_hns, 0, &fmt, None) }
        .map_err(|err| {
            format_wasapi_error("Failed to initialize exclusive capture client", &err)
        })?;
    log::info!(
        "WASAPI capture opened in exclusive timer mode: {}ch @ {}Hz ({:?})",
        spec.channels,
        spec.sample_rate,
        spec.kind
    );
    Ok(InitializedClient {
        client,
        spec,
        event_driven: false,
        exclusive: true,
    })
}

fn try_exclusive_event_init(
    device: &IMMDevice,
    fmt: &WAVEFORMATEX,
    period_hns: i64,
    event: &EventHandle,
) -> Result<IAudioClient, windows::core::Error> {
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    let first = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            period_hns,
            period_hns,
            fmt,
            None,
        )
    };
    let client = match first {
        Ok(()) => client,
        Err(err) if err.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
            let frames = unsafe { client.GetBufferSize()? };
            let aligned_hns =
                ((f64::from(frames) * 10_000_000.0) / f64::from(fmt.nSamplesPerSec) + 0.5) as i64;
            let client2: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
            unsafe {
                client2.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    aligned_hns,
                    aligned_hns,
                    fmt,
                    None,
                )?;
            }
            client2
        }
        Err(err) => return Err(err),
    };
    unsafe { client.SetEventHandle(event.raw())? };
    Ok(client)
}

struct RenderSide {
    client: IAudioClient,
    service: IAudioRenderClient,
    spec: PcmSpec,
    buf_frames: u32,
    event: EventHandle,
    event_driven: bool,
    ring: AudioRing,
    resampler: LinearResampler,
}

#[allow(clippy::too_many_arguments)]
fn run_wasapi_pump(
    capture_id: &str,
    with_render: bool,
    stop_event: Arc<EventHandle>,
    render_enabled: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
    record_tap: RecordTap,
    generation: u64,
    ready_tx: mpsc::Sender<Result<(), String>>,
    err_sender: SyncSender<AudioCommand>,
) {
    let setup = (|| -> Result<_, String> {
        let com = ComGuard::init()?;
        let enumerator = create_enumerator()?;

        let capture_device = open_capture_device(&enumerator, capture_id)?;
        let capture_event = EventHandle::create()?;

        let capture_init = match init_shared_client(&capture_device, &capture_event, "capture") {
            Ok(init) => init,
            Err((err, msg)) if err.code() == AUDCLNT_E_UNSUPPORTED_FORMAT => {
                log::warn!(
                    "WASAPI shared capture rejected with AUDCLNT_E_UNSUPPORTED_FORMAT; \
                     retrying exclusive mode for USB capture card compatibility"
                );
                init_exclusive_capture_fallback(&capture_device, &capture_event)
                    .map_err(|fallback_err| format!("{msg}; {fallback_err}"))?
            }
            Err((_, msg)) => return Err(msg),
        };

        let capture_client = capture_init.client;
        let capture_spec = capture_init.spec;
        let capture_service: IAudioCaptureClient = unsafe { capture_client.GetService() }
            .map_err(|err| format_wasapi_error("Failed to open capture service", &err))?;

        let render = if with_render {
            // SAFETY: queries the Windows default console audio output device.
            let render_device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                .map_err(|err| format_wasapi_error("No default audio output device found", &err))?;
            let render_event = EventHandle::create()?;
            let render_init = init_shared_client(&render_device, &render_event, "output")
                .map_err(|(_, msg)| msg)?;
            let render_client = render_init.client;
            let render_spec = render_init.spec;
            let render_buf_frames = unsafe { render_client.GetBufferSize() }
                .map_err(|err| format_wasapi_error("Failed to query output buffer size", &err))?;
            let render_service: IAudioRenderClient = unsafe { render_client.GetService() }
                .map_err(|err| format_wasapi_error("Failed to open output service", &err))?;

            log::debug!(
                "WASAPI bridge: in={}ch @ {}Hz ({:?}) -> out={}ch @ {}Hz ({:?})",
                capture_spec.channels,
                capture_spec.sample_rate,
                capture_spec.kind,
                render_spec.channels,
                render_spec.sample_rate,
                render_spec.kind,
            );

            // Pre-fill the render buffer with silence before starting playback.
            unsafe {
                let _ = render_service.GetBuffer(render_buf_frames).map(|_| {
                    let _ = render_service
                        .ReleaseBuffer(render_buf_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                });
                render_client
                    .Start()
                    .map_err(|err| format_wasapi_error("Cannot start audio output stream", &err))?;
            }
            Some(RenderSide {
                client: render_client,
                service: render_service,
                spec: render_spec,
                buf_frames: render_buf_frames,
                event: render_event,
                event_driven: render_init.event_driven,
                ring: AudioRing::new(render_spec.sample_rate),
                resampler: LinearResampler::new(capture_spec.sample_rate, render_spec.sample_rate),
            })
        } else {
            log::debug!(
                "WASAPI capture-only tap: in={}ch @ {}Hz ({:?})",
                capture_spec.channels,
                capture_spec.sample_rate,
                capture_spec.kind,
            );
            None
        };

        if let Err(err) = unsafe { capture_client.Start() } {
            if let Some(ref r) = render {
                let _ = unsafe { r.client.Stop() };
            }
            return Err(format_wasapi_error(
                "Cannot start audio capture stream",
                &err,
            ));
        }

        let all_event_driven =
            capture_init.event_driven && render.as_ref().is_none_or(|r| r.event_driven);

        Ok((
            com,
            capture_client,
            capture_service,
            capture_spec,
            capture_event,
            render,
            all_event_driven,
            capture_init.exclusive,
        ))
    })();

    let (
        _com,
        capture_client,
        capture_service,
        capture_spec,
        capture_event,
        mut render,
        all_event_driven,
        capture_exclusive,
    ) = match setup {
        Ok(state) => {
            let _ = ready_tx.send(Ok(()));
            state
        }
        Err(message) => {
            let _ = ready_tx.send(Err(message));
            return;
        }
    };

    let mut record_resampler =
        LinearResampler::new(capture_spec.sample_rate, RECORDING_AUDIO_SAMPLE_RATE);
    let mut record_buf: Vec<i16> = Vec::with_capacity(2048);
    let wait_timeout_ms = if all_event_driven { 50 } else { 10 };
    let mut captured_frames = 0u64;
    let mut rendered_frames = 0u64;
    let mut peak = 0.0f32;

    let pump_error = loop {
        let wait = if let Some(ref r) = render {
            let handles = [stop_event.raw(), capture_event.raw(), r.event.raw()];
            // SAFETY: all handles remain valid for the lifetime of this loop.
            unsafe { WaitForMultipleObjects(&handles, false, wait_timeout_ms) }
        } else {
            let handles = [stop_event.raw(), capture_event.raw()];
            // SAFETY: all handles remain valid for the lifetime of this loop.
            unsafe { WaitForMultipleObjects(&handles, false, wait_timeout_ms) }
        };
        if wait == WAIT_OBJECT_0 {
            break None;
        }

        let capture_signaled = wait.0 == WAIT_OBJECT_0.0 + 1;
        if !capture_exclusive || !all_event_driven || capture_signaled {
            let tap_sender = record_tap.lock().unwrap_or_else(|e| e.into_inner()).clone();
            record_buf.clear();
            match drain_capture_packets(
                &capture_service,
                capture_spec,
                capture_exclusive,
                render.as_mut(),
                tap_sender
                    .is_some()
                    .then_some((&mut record_resampler, &mut record_buf)),
                &mut peak,
            ) {
                Ok(frames) => captured_frames += frames,
                Err(message) => break Some(message),
            }
            if let Some(tx) = tap_sender {
                if !record_buf.is_empty() {
                    let samples = std::mem::take(&mut record_buf);
                    let _ = tx.try_send(RecordedAudioChunk {
                        samples,
                        captured_at: Instant::now(),
                    });
                }
            }
        }

        if let Some(ref mut r) = render {
            let gain = if render_enabled.load(Ordering::Relaxed) {
                f32::from_bits(gain_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            match fill_render_buffer(
                &r.client,
                &r.service,
                r.spec,
                r.buf_frames,
                &mut r.ring,
                gain,
            ) {
                Ok(frames) => rendered_frames += frames,
                Err(message) => break Some(message),
            }
        }
    };

    log::debug!(
        "WASAPI pump exited: captured={captured_frames} frames, rendered={rendered_frames} frames, peak={peak:.4}"
    );

    // SAFETY: clean shutdown of active clients before COM objects drop.
    unsafe {
        let _ = capture_client.Stop();
        if let Some(ref r) = render {
            let _ = r.client.Stop();
        }
    }

    if let Some(message) = pump_error {
        let _ = err_sender.try_send(AudioCommand::StreamError {
            generation,
            message,
        });
    }
}

fn push_stereo_i16(dst: &mut Vec<i16>, stereo: [f32; 2]) {
    let left = (stereo[0].clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let right = (stereo[1].clamp(-1.0, 1.0) * 32767.0).round() as i16;
    dst.push(left);
    dst.push(right);
}

fn drain_capture_packets(
    capture_service: &IAudioCaptureClient,
    spec: PcmSpec,
    exclusive: bool,
    mut render: Option<&mut RenderSide>,
    mut record: Option<(&mut LinearResampler, &mut Vec<i16>)>,
    peak: &mut f32,
) -> Result<u64, String> {
    let mut total = 0u64;
    loop {
        if !exclusive {
            // In shared mode, `GetNextPacketSize` tells us whether a packet is queued.
            // (In exclusive event mode, MSDN specifies `GetNextPacketSize` may return 0 and
            // callers should invoke `GetBuffer` directly.)
            // SAFETY: `capture_service` is started and owned exclusively by this pump thread.
            let packet_frames = unsafe { capture_service.GetNextPacketSize() }
                .map_err(|err| format_wasapi_error("Capture audio stream error", &err))?;
            if packet_frames == 0 {
                return Ok(total);
            }
        }

        let mut data_ptr = ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        unsafe {
            capture_service
                .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                .map_err(|err| format_wasapi_error("Capture audio read error", &err))?;
        }
        if frames == 0 {
            return Ok(total);
        }

        let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null();
        if silent {
            for _ in 0..frames {
                if let Some(r) = render.as_deref_mut() {
                    r.resampler
                        .push_frame([0.0, 0.0], |out| r.ring.push_frame(out));
                }
                if let Some((resampler, buf)) = record.as_mut() {
                    resampler.push_frame([0.0, 0.0], |out| push_stereo_i16(buf, out));
                }
            }
        } else {
            let total_bytes = frames as usize * spec.block_align;
            // SAFETY: WASAPI guarantees `data_ptr` holds `frames * block_align` readable bytes
            // until `ReleaseBuffer` is called.
            let raw = unsafe { slice::from_raw_parts(data_ptr, total_bytes) };
            for frame_bytes in raw.chunks_exact(spec.block_align) {
                let stereo = spec.decode_frame_to_stereo(frame_bytes);
                *peak = peak.max(stereo[0].abs()).max(stereo[1].abs());
                if let Some(r) = render.as_deref_mut() {
                    r.resampler.push_frame(stereo, |out| r.ring.push_frame(out));
                }
                if let Some((resampler, buf)) = record.as_mut() {
                    resampler.push_frame(stereo, |out| push_stereo_i16(buf, out));
                }
            }
        }
        total += u64::from(frames);

        unsafe {
            capture_service
                .ReleaseBuffer(frames)
                .map_err(|err| format_wasapi_error("Capture audio release error", &err))?;
        }

        if exclusive {
            return Ok(total);
        }
    }
}

fn fill_render_buffer(
    render_client: &IAudioClient,
    render_service: &IAudioRenderClient,
    spec: PcmSpec,
    buffer_frames: u32,
    ring: &mut AudioRing,
    gain: f32,
) -> Result<u64, String> {
    // SAFETY: `render_client` and `render_service` are started and owned by this pump thread.
    let padding = unsafe { render_client.GetCurrentPadding() }
        .map_err(|err| format_wasapi_error("Audio playback stream error", &err))?;
    let available = buffer_frames.saturating_sub(padding);
    if available == 0 {
        return Ok(0);
    }

    let data_ptr = unsafe { render_service.GetBuffer(available) }
        .map_err(|err| format_wasapi_error("Audio playback buffer error", &err))?;
    if !data_ptr.is_null() {
        let total_bytes = available as usize * spec.block_align;
        // SAFETY: WASAPI guarantees `data_ptr` holds `available * block_align` writable bytes
        // until `ReleaseBuffer` is called.
        let dst = unsafe { slice::from_raw_parts_mut(data_ptr, total_bytes) };
        for frame_bytes in dst.chunks_exact_mut(spec.block_align) {
            let stereo = ring.pop_frame();
            spec.encode_stereo_to_frame(frame_bytes, stereo, gain);
        }
    }
    unsafe {
        render_service
            .ReleaseBuffer(available, 0)
            .map_err(|err| format_wasapi_error("Audio playback release error", &err))?;
    }
    Ok(u64::from(available))
}

fn format_wasapi_error(context: &str, err: &windows::core::Error) -> String {
    let code = err.code();
    let detail = if code == AUDCLNT_E_UNSUPPORTED_FORMAT {
        "unsupported audio format (AUDCLNT_E_UNSUPPORTED_FORMAT)"
    } else if code == AUDCLNT_E_DEVICE_INVALIDATED {
        "audio device was disconnected or changed (AUDCLNT_E_DEVICE_INVALIDATED)"
    } else if code == AUDCLNT_E_DEVICE_IN_USE {
        "audio device is in exclusive use by another application (AUDCLNT_E_DEVICE_IN_USE)"
    } else if code == AUDCLNT_E_ENDPOINT_CREATE_FAILED {
        "failed to create audio endpoint (AUDCLNT_E_ENDPOINT_CREATE_FAILED)"
    } else if code == AUDCLNT_E_SERVICE_NOT_RUNNING {
        "Windows Audio service is not running (AUDCLNT_E_SERVICE_NOT_RUNNING)"
    } else {
        return format!("{context}: {err}");
    };
    format!("{context}: {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(index: u32, id: &str, name: &str) -> DesktopAudioEntry {
        DesktopAudioEntry {
            index,
            id: id.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn prefers_explicit_then_video_token_then_capture_hints_then_first() {
        let list = vec![
            dev(0, "mic", "Microphone (Realtek Audio)"),
            dev(1, "ms2109", "数字音频接口 (2- USB Digital Audio)"),
            dev(2, "elgato", "HDMI Capture (Elgato Cam Link)"),
        ];

        assert_eq!(
            choose_audio_device(&list, Some(0), Some("Elgato Cam Link")).map(|d| d.index),
            Some(0)
        );
        assert_eq!(
            choose_audio_device(&list, None, Some("Elgato Cam Link")).map(|d| d.index),
            Some(2)
        );
        // Generic "USB Video" falls back to capture card audio hint (MS2109 / USB Digital Audio).
        assert_eq!(
            choose_audio_device(&list, None, Some("USB Video")).map(|d| d.index),
            Some(1)
        );

        let generic = vec![dev(0, "line1", "Line In"), dev(1, "mic2", "Built-in Mic")];
        assert_eq!(
            choose_audio_device(&generic, None, Some("USB Video")).map(|d| d.index),
            Some(0)
        );
    }

    #[test]
    fn ring_prebuffers_plays_and_caps_overflow_drift() {
        let mut ring = AudioRing::new(48_000);
        // Before reaching prebuffer threshold, pop returns silence.
        for _ in 0..10 {
            ring.push_frame([0.5, -0.5]);
        }
        assert_eq!(ring.pop_frame(), [0.0, 0.0]);

        // Fill past prebuffer -> pops real audio.
        for i in 0..ring.prebuffer_frames {
            ring.push_frame([i as f32, -(i as f32)]);
        }
        assert_eq!(ring.pop_frame(), [0.5, -0.5]);

        // Overflowing beyond capacity trims back down so latency stays bounded.
        let cap = ring.capacity();
        for _ in 0..(cap * 2) {
            ring.push_frame([0.25, 0.25]);
        }
        assert!(ring.len() <= cap);
        assert!(ring.len() >= ring.target_frames);
    }

    #[test]
    fn resampler_handles_passthrough_upsample_and_downsample() {
        let mut same = LinearResampler::new(48_000, 48_000);
        let mut out = Vec::new();
        for i in 0..10 {
            same.push_frame([i as f32, i as f32], |f| out.push(f));
        }
        assert_eq!(out.len(), 10);

        let mut up = LinearResampler::new(44_100, 48_000);
        let mut up_out = Vec::new();
        for _ in 0..4410 {
            up.push_frame([0.5, -0.5], |f| up_out.push(f));
        }
        assert!(
            (up_out.len() as i32 - 4800).abs() <= 2,
            "got {}",
            up_out.len()
        );

        let mut down = LinearResampler::new(96_000, 48_000);
        let mut down_out = Vec::new();
        for _ in 0..9600 {
            down.push_frame([0.25, 0.25], |f| down_out.push(f));
        }
        assert!(
            (down_out.len() as i32 - 4800).abs() <= 2,
            "got {}",
            down_out.len()
        );
    }

    #[test]
    fn pcm_spec_decodes_and_encodes_mono_stereo_and_surround() {
        let mono_f32 = PcmSpec {
            sample_rate: 48_000,
            channels: 1,
            block_align: 4,
            kind: SampleKind::F32,
        };
        assert_eq!(
            mono_f32.decode_frame_to_stereo(&0.4f32.to_le_bytes()),
            [0.4, 0.4]
        );
        let mut mono_out = [0u8; 4];
        mono_f32.encode_stereo_to_frame(&mut mono_out, [0.4, 0.8], 0.5);
        assert!((f32::from_le_bytes(mono_out) - 0.3).abs() < 1e-6);

        let surround_f32 = PcmSpec {
            sample_rate: 48_000,
            channels: 6,
            block_align: 24,
            kind: SampleKind::F32,
        };
        let mut surround_out = [0xFFu8; 24];
        surround_f32.encode_stereo_to_frame(&mut surround_out, [0.5, -0.5], 0.5);
        let samples: Vec<f32> = surround_out
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        assert!((samples[0] - 0.25).abs() < 1e-6);
        assert!((samples[1] + 0.25).abs() < 1e-6);
        assert_eq!(&samples[2..], &[0.0, 0.0, 0.0, 0.0]);

        let stereo_i16 = PcmSpec {
            sample_rate: 48_000,
            channels: 2,
            block_align: 4,
            kind: SampleKind::I16,
        };
        let mut i16_buf = [0u8; 4];
        stereo_i16.encode_stereo_to_frame(&mut i16_buf, [0.5, -0.5], 1.0);
        let decoded = stereo_i16.decode_frame_to_stereo(&i16_buf);
        assert!((decoded[0] - 0.5).abs() < 1e-3);
        assert!((decoded[1] + 0.5).abs() < 1e-3);
    }

    #[test]
    #[ignore]
    fn probe_live_wasapi() {
        let _ =
            env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("debug"))
                .try_init();
        let _com = ComGuard::init().expect("com");
        let devices = enumerate_input_devices().expect("enumerate");
        assert!(!devices.is_empty(), "no audio input devices found");

        // Test every available input device (both MS2109 exclusive fallback and standard shared devices)
        // plus rapid restart to ensure exclusive handles are released cleanly.
        for round in 0..2 {
            for dev in &devices {
                let (tx, rx) = sync_channel::<AudioCommand>(8);
                let tap: RecordTap = Arc::new(Mutex::new(None));
                let monitor = spawn_wasapi_pump(dev, 0.25, true, tap, round + 1, tx)
                    .unwrap_or_else(|e| panic!("round {round} failed on {}: {e}", dev.name));
                std::thread::sleep(std::time::Duration::from_millis(250));
                if let Ok(AudioCommand::StreamError { message, .. }) = rx.try_recv() {
                    panic!("round {round} StreamError on {}: {message}", dev.name);
                }
                monitor.stop();
            }
        }
    }
}
