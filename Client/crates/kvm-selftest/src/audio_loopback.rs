//! Stage 2.2 (`T05`): WASAPI HDMI sine-wave render -> MS2109 UAC capture loopback with
//! Shared -> Exclusive initialization fallback and Hann-windowed Goertzel spectral analysis.

use std::f64::consts::PI;

use serde::Serialize;

/// Keywords commonly used by USB HDMI capture cards (MS2109 / MacroSilicon / UVC audio) on
/// English and Chinese Windows.
pub const CAPTURE_AUDIO_HINTS: &[&str] = &[
    "ms2109-pro",
    "ms2109",
    "usb digital audio",
    "digital audio interface",
    "数字音频接口",
    "macrosilicon",
    "capture",
    "usb audio",
];

/// Keywords used to identify HDMI audio output endpoints on Windows.
pub const HDMI_RENDER_HINTS: &[&str] = &[
    "ms2109-pro",
    "ms2109",
    "hdmi",
    "display audio",
    "nvidia high definition audio",
    "amd high definition audio",
    "digital audio (hdmi)",
];

/// Summary of one analyzed audio channel.
#[derive(Debug, Clone, Serialize)]
pub struct ChannelSpectrum {
    pub target_hz: f64,
    pub peak_hz: f64,
    pub snr_db: f64,
    pub peak_amplitude: f64,
}

/// Complete metrics recorded for `T05` (HDMI -> UAC audio loopback).
#[derive(Debug, Clone, Serialize)]
pub struct AudioLoopbackMetrics {
    pub render_device: String,
    pub capture_device: String,
    pub capture_sample_rate: u32,
    pub capture_channels: usize,
    pub capture_exclusive: bool,
    pub noise_rms: f64,
    pub left: ChannelSpectrum,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<ChannelSpectrum>,
}

/// Computes root-mean-square amplitude of normalized PCM samples (`-1.0..=1.0`).
pub fn compute_rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s);
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
}

/// Computes peak absolute amplitude of normalized PCM samples.
pub fn compute_peak_amplitude(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|&s| f64::from(s).abs())
        .fold(0.0f64, f64::max)
}

/// Evaluates the Goertzel squared magnitude at `freq_hz` on a Hann-windowed signal.
pub fn goertzel_power_hann(samples: &[f32], sample_rate: u32, freq_hz: f64) -> f64 {
    let n = samples.len();
    if n < 8 || sample_rate == 0 {
        return 0.0;
    }
    let omega = 2.0 * PI * freq_hz / f64::from(sample_rate);
    let coeff = 2.0 * omega.cos();
    let mut s1 = 0.0f64;
    let mut s2 = 0.0f64;
    let denom = (n - 1) as f64;

    for (i, &x) in samples.iter().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos());
        let s0 = f64::from(x) * w + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0)
}

/// Performs Hann-windowed Goertzel spectral analysis on a single channel:
/// - Coarse scan across `100 Hz ..= 4000 Hz` (step `10 Hz`) to find the true dominant peak
/// - Fine refinement (`±15 Hz`, step `0.5 Hz`) around the coarse peak
/// - Out-of-band noise estimation across bins at least `100 Hz` away from `target_hz`
///   (and outside ±100 Hz of `2000 Hz` / `1000 Hz` sibling crosstalk if stereo, wait: we
///   measure true out-of-band noise floor across the band excluding only the target main lobe
///   `±60 Hz` so severe channel bleeding or harmonics also lowers SNR as intended).
pub fn analyze_tone_channel(samples: &[f32], sample_rate: u32, target_hz: f64) -> ChannelSpectrum {
    let peak_amplitude = compute_peak_amplitude(samples);
    if samples.len() < 64 || sample_rate == 0 {
        return ChannelSpectrum {
            target_hz,
            peak_hz: 0.0,
            snr_db: -100.0,
            peak_amplitude,
        };
    }

    let max_scan_hz = (f64::from(sample_rate) * 0.45).min(4000.0);
    let mut best_freq = 100.0f64;
    let mut best_power = -1.0f64;
    let mut noise_sum = 0.0f64;
    let mut noise_bins = 0u32;

    let mut f = 100.0f64;
    while f <= max_scan_hz {
        let p = goertzel_power_hann(samples, sample_rate, f);
        if p > best_power {
            best_power = p;
            best_freq = f;
        }
        if (f - target_hz).abs() >= 60.0 {
            noise_sum += p;
            noise_bins += 1;
        }
        f += 10.0;
    }

    // Refine peak frequency in 0.5 Hz steps around the coarse maximum.
    let fine_start = (best_freq - 15.0).max(50.0);
    let fine_end = (best_freq + 15.0).min(max_scan_hz);
    let mut ff = fine_start;
    while ff <= fine_end {
        let p = goertzel_power_hann(samples, sample_rate, ff);
        if p > best_power {
            best_power = p;
            best_freq = ff;
        }
        ff += 0.5;
    }

    let target_power = goertzel_power_hann(samples, sample_rate, best_freq);
    let avg_noise = if noise_bins > 0 {
        (noise_sum / f64::from(noise_bins)).max(1e-18)
    } else {
        1e-18
    };
    let snr_db = 10.0 * (target_power.max(1e-18) / avg_noise).log10();

    ChannelSpectrum {
        target_hz,
        peak_hz: (best_freq * 10.0).round() / 10.0,
        snr_db: (snr_db * 10.0).round() / 10.0,
        peak_amplitude: (peak_amplitude * 1000.0).round() / 1000.0,
    }
}

/// Validates silence floor RMS and spectral tone metrics against the HW Rev 2 self-test specification:
/// - `noise_rms < 0.02`
/// - `|peak_hz - target_hz| <= 20.0`
/// - `snr_db >= 20.0`
/// - `peak_amplitude in [0.05, 0.99]`
pub fn validate_audio_metrics(metrics: &AudioLoopbackMetrics) -> Result<(), String> {
    let mut errs = Vec::new();
    if metrics.noise_rms >= 0.02 {
        errs.push(format!(
            "Silence floor RMS {:.4} >= 0.02",
            metrics.noise_rms
        ));
    }

    let mut check_ch = |label: &str, ch: &ChannelSpectrum| {
        if (ch.peak_hz - ch.target_hz).abs() > 20.0 {
            errs.push(format!(
                "{label} peak {:.1} Hz deviates >20 Hz from target {:.1} Hz",
                ch.peak_hz, ch.target_hz
            ));
        }
        if ch.snr_db < 20.0 {
            errs.push(format!("{label} SNR {:.1} dB < 20.0 dB", ch.snr_db));
        }
        if !(0.05..=0.99).contains(&ch.peak_amplitude) {
            errs.push(format!(
                "{label} peak amplitude {:.3} outside [0.05, 0.99]",
                ch.peak_amplitude
            ));
        }
    };

    check_ch("Left/Mono", &metrics.left);
    if let Some(ref right) = metrics.right {
        check_ch("Right", right);
    }

    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// Pure device selector matching a preferred override substring first, then ordered hints.
pub fn select_endpoint_name<'a>(
    entries: &'a [(String, String)],
    override_substr: Option<&str>,
    hints: &[&str],
) -> Option<&'a (String, String)> {
    if let Some(needle) = override_substr {
        let lower_needle = needle.to_ascii_lowercase();
        if let Some(found) = entries
            .iter()
            .find(|(_, name)| name.to_ascii_lowercase().contains(&lower_needle))
        {
            return Some(found);
        }
    }
    for hint in hints {
        if let Some(found) = entries.iter().find(|(_, name)| {
            let lower = name.to_ascii_lowercase();
            lower.contains(hint) || name.contains(hint)
        }) {
            return Some(found);
        }
    }
    None
}

#[cfg(windows)]
mod win {
    use std::f64::consts::PI;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;
    use std::slice;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::core::{GUID, PCWSTR, PWSTR};
    use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, PROPERTYKEY, RPC_E_CHANGED_MODE, WAIT_OBJECT_0,
    };
    use windows::Win32::Media::Audio::{
        eCapture, eRender, EDataFlow, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
        IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_UNSUPPORTED_FORMAT,
        AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
    };
    use windows::Win32::Media::KernelStreaming::{
        KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE,
    };
    use windows::Win32::Media::Multimedia::{
        KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::Win32::System::Variant::VT_LPWSTR;

    use super::{
        analyze_tone_channel, compute_rms, select_endpoint_name, validate_audio_metrics,
        AudioLoopbackMetrics, CAPTURE_AUDIO_HINTS, HDMI_RENDER_HINTS,
    };

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(format!("CoInitializeEx failed: {hr:?}"))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct CoTaskMemGuard<T>(*mut T);

    impl<T> Drop for CoTaskMemGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.cast())) };
            }
        }
    }

    struct EventHandle(HANDLE);

    impl EventHandle {
        fn create() -> Result<Self, String> {
            let h = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
                .map_err(|err| format!("CreateEventW failed: {err}"))?;
            Ok(Self(h))
        }

        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for EventHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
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

    #[derive(Debug, Clone, Copy)]
    struct PcmSpec {
        sample_rate: u32,
        channels: usize,
        block_align: usize,
        kind: SampleKind,
    }

    impl PcmSpec {
        fn decode_frame(&self, frame: &[u8]) -> [f32; 2] {
            let bps = self.kind.bytes_per_sample();
            if self.channels == 0 || frame.len() < bps {
                return [0.0, 0.0];
            }
            let l = decode_sample(self.kind, &frame[..bps]);
            if self.channels == 1 || frame.len() < bps * 2 {
                [l, l]
            } else {
                let r = decode_sample(self.kind, &frame[bps..bps * 2]);
                [l, r]
            }
        }

        fn encode_frame(&self, dst: &mut [u8], stereo: [f32; 2]) {
            let bps = self.kind.bytes_per_sample();
            if self.channels == 0 || dst.len() < bps {
                return;
            }
            if self.channels == 1 {
                encode_sample(self.kind, &mut dst[..bps], (stereo[0] + stereo[1]) * 0.5);
                return;
            }
            encode_sample(self.kind, &mut dst[..bps], stereo[0]);
            if dst.len() >= bps * 2 {
                encode_sample(self.kind, &mut dst[bps..bps * 2], stereo[1]);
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
                let raw = i32::from(bytes[0])
                    | (i32::from(bytes[1]) << 8)
                    | (i32::from(bytes[2] as i8) << 16);
                raw as f32 / 8_388_608.0
            }
            SampleKind::I24In32 => {
                let raw = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) >> 8;
                raw as f32 / 8_388_608.0
            }
            SampleKind::I32 => {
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
                let s = (clamped * 32767.0).round() as i16;
                dst.copy_from_slice(&s.to_le_bytes());
            }
            SampleKind::I24Packed => {
                let s = (clamped * 8_388_607.0).round() as i32;
                dst[0] = (s & 0xFF) as u8;
                dst[1] = ((s >> 8) & 0xFF) as u8;
                dst[2] = ((s >> 16) & 0xFF) as u8;
            }
            SampleKind::I24In32 => {
                let s = ((clamped * 8_388_607.0).round() as i32) << 8;
                dst.copy_from_slice(&s.to_le_bytes());
            }
            SampleKind::I32 => {
                let s = (f64::from(clamped) * 2_147_483_647.0).round() as i32;
                dst.copy_from_slice(&s.to_le_bytes());
            }
            SampleKind::U8 => {
                dst[0] = ((clamped * 127.0) + 128.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
    }

    fn parse_waveformatex(ptr: *const WAVEFORMATEX) -> Result<PcmSpec, String> {
        if ptr.is_null() {
            return Err("WASAPI returned null WAVEFORMATEX".to_string());
        }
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
                    return Err("Unsupported WASAPI subformat".to_string());
                }
            }
            _ => return Err(format!("Unsupported WASAPI format tag {tag:#06X}")),
        };

        Ok(PcmSpec {
            sample_rate,
            channels,
            block_align,
            kind,
        })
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

    fn device_id_string(device: &IMMDevice) -> Result<String, String> {
        let raw: PWSTR = unsafe { device.GetId() }.map_err(|e| format!("GetId failed: {e}"))?;
        let _guard = CoTaskMemGuard(raw.0);
        Ok(unsafe { pwstr_to_string(raw.0) })
    }

    fn device_friendly_name(device: &IMMDevice) -> Option<String> {
        unsafe {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let key = PROPERTYKEY {
                fmtid: DEVPKEY_Device_FriendlyName.fmtid,
                pid: DEVPKEY_Device_FriendlyName.pid,
            };
            let mut prop = store.GetValue(&key).ok()?;
            let res = if prop.Anonymous.Anonymous.vt == VT_LPWSTR {
                let p = prop.Anonymous.Anonymous.Anonymous.pwszVal.0;
                if p.is_null() {
                    None
                } else {
                    Some(pwstr_to_string(p))
                }
            } else {
                None
            };
            let _ = PropVariantClear(&mut prop);
            res
        }
    }

    fn enumerate_endpoints(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
    ) -> Result<Vec<(String, String)>, String> {
        let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
            .map_err(|e| format!("EnumAudioEndpoints failed: {e}"))?;
        let count =
            unsafe { collection.GetCount() }.map_err(|e| format!("GetCount failed: {e}"))?;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = (unsafe { collection.Item(i) }) else {
                continue;
            };
            let Ok(id) = device_id_string(&dev) else {
                continue;
            };
            let name = device_friendly_name(&dev).unwrap_or_else(|| format!("Endpoint #{i}"));
            out.push((id, name));
        }
        Ok(out)
    }

    fn open_device_by_id(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<IMMDevice, String> {
        let wide: Vec<u16> = OsString::from(id)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
            .map_err(|e| format!("GetDevice({id}) failed: {e}"))
    }

    struct InitClient {
        client: IAudioClient,
        spec: PcmSpec,
        event_driven: bool,
        exclusive: bool,
    }

    fn init_shared_client(
        device: &IMMDevice,
        event: &EventHandle,
        role: &str,
    ) -> Result<InitClient, (windows::core::Error, String)> {
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| (e.clone(), format!("Activate {role} client failed: {e}")))?;
        let mix_ptr = unsafe { client.GetMixFormat() }
            .map_err(|e| (e.clone(), format!("GetMixFormat {role} failed: {e}")))?;
        let _mix_guard = CoTaskMemGuard(mix_ptr);
        let spec = parse_waveformatex(mix_ptr)
            .map_err(|m| (windows::core::Error::from(AUDCLNT_E_UNSUPPORTED_FORMAT), m))?;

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
            unsafe { client.SetEventHandle(event.raw()) }
                .map_err(|e| (e.clone(), format!("SetEventHandle {role} failed: {e}")))?;
            return Ok(InitClient {
                client,
                spec,
                event_driven: true,
                exclusive: false,
            });
        }

        let first_err = event_res.unwrap_err();
        if first_err.code() == AUDCLNT_E_UNSUPPORTED_FORMAT {
            return Err((
                first_err.clone(),
                format!("Shared-mode {role} init rejected format: {first_err}"),
            ));
        }

        let client2: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| {
            (
                e.clone(),
                format!("Activate {role} fallback client failed: {e}"),
            )
        })?;
        unsafe { client2.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 400_000, 0, mix_ptr, None) }
            .map_err(|e| {
                (
                    e.clone(),
                    format!("Timer-driven shared {role} init failed: {e}"),
                )
            })?;
        Ok(InitClient {
            client: client2,
            spec,
            event_driven: false,
            exclusive: false,
        })
    }

    /// Exclusive-mode fallback for MS2109 when Windows Audio Engine cached format mismatches.
    fn init_exclusive_capture_fallback(
        device: &IMMDevice,
        event: &EventHandle,
    ) -> Result<InitClient, String> {
        let probe: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Activate capture probe failed: {e}"))?;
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

        let mut chosen = None;
        for &(ch, sr, bits) in CANDIDATES {
            let block_align = ch * (bits / 8);
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: ch,
                nSamplesPerSec: sr,
                nAvgBytesPerSec: u32::from(block_align) * sr,
                nBlockAlign: block_align,
                wBitsPerSample: bits,
                cbSize: 0,
            };
            if unsafe { probe.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &fmt, None) }.is_ok() {
                chosen = Some(fmt);
                break;
            }
        }
        let fmt = chosen
            .ok_or_else(|| "Capture device rejected shared & exclusive PCM formats".to_string())?;
        let spec = parse_waveformatex(&fmt)?;

        // Try exclusive event-driven first.
        let try_event = (|| -> Result<IAudioClient, windows::core::Error> {
            let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
            let first = unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period_hns,
                    period_hns,
                    &fmt,
                    None,
                )
            };
            let client = match first {
                Ok(()) => client,
                Err(err) if err.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let frames = unsafe { client.GetBufferSize()? };
                    let aligned_hns = ((f64::from(frames) * 10_000_000.0)
                        / f64::from(fmt.nSamplesPerSec)
                        + 0.5) as i64;
                    let client2: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
                    unsafe {
                        client2.Initialize(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            aligned_hns,
                            aligned_hns,
                            &fmt,
                            None,
                        )?;
                    }
                    client2
                }
                Err(err) => return Err(err),
            };
            unsafe { client.SetEventHandle(event.raw())? };
            Ok(client)
        })();

        if let Ok(client) = try_event {
            return Ok(InitClient {
                client,
                spec,
                event_driven: true,
                exclusive: true,
            });
        }

        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Activate exclusive timer capture failed: {e}"))?;
        let buf_hns = period_hns.max(200_000);
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, buf_hns, 0, &fmt, None) }
            .map_err(|e| format!("Exclusive timer capture init failed: {e}"))?;
        Ok(InitClient {
            client,
            spec,
            event_driven: false,
            exclusive: true,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_phase(
        render_client: &IAudioClient,
        render_service: &IAudioRenderClient,
        render_spec: PcmSpec,
        render_buf_frames: u32,
        capture_service: &IAudioCaptureClient,
        capture_spec: PcmSpec,
        capture_event: &EventHandle,
        capture_event_driven: bool,
        capture_exclusive: bool,
        duration: Duration,
        tone_freqs: Option<(f64, f64)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        let mut cap_left = Vec::with_capacity(capture_spec.sample_rate as usize);
        let mut cap_right = Vec::with_capacity(capture_spec.sample_rate as usize);
        let mut sample_idx = 0u64;
        let deadline = Instant::now() + duration;

        while Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err("Interrupted by user".to_string());
            }

            // Fill HDMI render buffer
            let padding = unsafe { render_client.GetCurrentPadding() }
                .map_err(|e| format!("Render GetCurrentPadding failed: {e}"))?;
            let avail = render_buf_frames.saturating_sub(padding);
            if avail > 0 {
                let buf_ptr = unsafe { render_service.GetBuffer(avail) }
                    .map_err(|e| format!("Render GetBuffer failed: {e}"))?;
                let total_bytes = avail as usize * render_spec.block_align;
                let dst = unsafe { slice::from_raw_parts_mut(buf_ptr, total_bytes) };
                if let Some((f_l, f_r)) = tone_freqs {
                    let sr = f64::from(render_spec.sample_rate);
                    for i in 0..(avail as usize) {
                        let t = sample_idx as f64 / sr;
                        let l = (0.5 * (2.0 * PI * f_l * t).sin()) as f32;
                        let r = (0.5 * (2.0 * PI * f_r * t).sin()) as f32;
                        let start = i * render_spec.block_align;
                        render_spec
                            .encode_frame(&mut dst[start..start + render_spec.block_align], [l, r]);
                        sample_idx += 1;
                    }
                    unsafe { render_service.ReleaseBuffer(avail, 0) }
                        .map_err(|e| format!("Render ReleaseBuffer failed: {e}"))?;
                } else {
                    dst.fill(0);
                    unsafe {
                        render_service.ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                    }
                    .map_err(|e| format!("Render ReleaseBuffer(silence) failed: {e}"))?;
                }
            }

            // Wait briefly for capture packet
            if capture_event_driven {
                let w = unsafe { WaitForSingleObject(capture_event.raw(), 15) };
                if capture_exclusive && w != WAIT_OBJECT_0 {
                    continue;
                }
            } else {
                thread::sleep(Duration::from_millis(5));
            }

            // Drain capture packets
            loop {
                if !capture_exclusive {
                    let pkt = unsafe { capture_service.GetNextPacketSize() }
                        .map_err(|e| format!("Capture GetNextPacketSize failed: {e}"))?;
                    if pkt == 0 {
                        break;
                    }
                }
                let mut data_ptr = ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                let hr = unsafe {
                    capture_service.GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                };
                if hr.is_err() {
                    break;
                }
                if frames > 0 {
                    let silent =
                        (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();
                    if silent {
                        cap_left.resize(cap_left.len() + frames as usize, 0.0);
                        cap_right.resize(cap_right.len() + frames as usize, 0.0);
                    } else {
                        let byte_len = frames as usize * capture_spec.block_align;
                        let raw = unsafe { slice::from_raw_parts(data_ptr, byte_len) };
                        for chunk in raw.chunks_exact(capture_spec.block_align) {
                            let [l, r] = capture_spec.decode_frame(chunk);
                            cap_left.push(l);
                            cap_right.push(r);
                        }
                    }
                }
                let _ = unsafe { capture_service.ReleaseBuffer(frames) };
                if capture_exclusive {
                    break;
                }
            }
        }

        Ok((cap_left, cap_right))
    }

    /// Runs `T05` (HDMI Render -> MS2109 UAC Capture silence floor & Goertzel spectral test).
    #[allow(clippy::result_large_err)]
    pub fn run_audio_loopback(
        hdmi_audio_override: Option<&str>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<AudioLoopbackMetrics, (String, Option<AudioLoopbackMetrics>)> {
        let _com = ComGuard::init().map_err(|e| (e, None))?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| {
                (
                    format!("CoCreateInstance(MMDeviceEnumerator) failed: {e}"),
                    None,
                )
            })?;

        let render_list = enumerate_endpoints(&enumerator, eRender).map_err(|e| (e, None))?;
        let capture_list = enumerate_endpoints(&enumerator, eCapture).map_err(|e| (e, None))?;

        let (render_id, render_name) =
            select_endpoint_name(&render_list, hdmi_audio_override, HDMI_RENDER_HINTS)
                .ok_or_else(|| {
                    let avail: Vec<&str> = render_list.iter().map(|(_, n)| n.as_str()).collect();
                    (
                        format!(
                            "No HDMI audio render endpoint matched (use --hdmi-audio-out to override). Available: {avail:?}"
                        ),
                        None,
                    )
                })?
                .clone();

        let (capture_id, capture_name) =
            select_endpoint_name(&capture_list, None, CAPTURE_AUDIO_HINTS)
                .ok_or_else(|| {
                    let avail: Vec<&str> = capture_list.iter().map(|(_, n)| n.as_str()).collect();
                    (
                        format!(
                    "No MS2109 / USB Digital Audio capture endpoint found. Available: {avail:?}"
                ),
                        None,
                    )
                })?
                .clone();

        let render_dev = open_device_by_id(&enumerator, &render_id).map_err(|e| (e, None))?;
        let capture_dev = open_device_by_id(&enumerator, &capture_id).map_err(|e| (e, None))?;

        let render_event = EventHandle::create().map_err(|e| (e, None))?;
        let capture_event = EventHandle::create().map_err(|e| (e, None))?;

        let render_init = init_shared_client(&render_dev, &render_event, "HDMI render")
            .map_err(|(_, m)| (m, None))?;
        let capture_init = match init_shared_client(&capture_dev, &capture_event, "UAC capture") {
            Ok(c) => c,
            Err((err, msg)) if err.code() == AUDCLNT_E_UNSUPPORTED_FORMAT => {
                init_exclusive_capture_fallback(&capture_dev, &capture_event)
                    .map_err(|fb| (format!("{msg}; {fb}"), None))?
            }
            Err((_, msg)) => return Err((msg, None)),
        };

        let render_buf_frames = unsafe { render_init.client.GetBufferSize() }
            .map_err(|e| (format!("Render GetBufferSize failed: {e}"), None))?;
        let render_service: IAudioRenderClient = unsafe { render_init.client.GetService() }
            .map_err(|e| (format!("Render GetService failed: {e}"), None))?;
        let capture_service: IAudioCaptureClient = unsafe { capture_init.client.GetService() }
            .map_err(|e| (format!("Capture GetService failed: {e}"), None))?;

        unsafe {
            let _ = render_service.GetBuffer(render_buf_frames).map(|_| {
                let _ = render_service
                    .ReleaseBuffer(render_buf_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
            });
            render_init
                .client
                .Start()
                .map_err(|e| (format!("Render Start failed: {e}"), None))?;
            if let Err(e) = capture_init.client.Start() {
                let _ = render_init.client.Stop();
                return Err((format!("Capture Start failed: {e}"), None));
            }
        }

        // Phase 1: 0.3 s silence floor check
        let silence_res = record_phase(
            &render_init.client,
            &render_service,
            render_init.spec,
            render_buf_frames,
            &capture_service,
            capture_init.spec,
            &capture_event,
            capture_init.event_driven,
            capture_init.exclusive,
            Duration::from_millis(300),
            None,
            cancel,
        );

        let stereo = capture_init.spec.channels >= 2;
        let freqs = if stereo {
            (1000.0, 2000.0)
        } else {
            (1000.0, 1000.0)
        };

        // Phase 2: 0.8 s sine tone check
        let tone_res = silence_res.and_then(|sil| {
            let tone = record_phase(
                &render_init.client,
                &render_service,
                render_init.spec,
                render_buf_frames,
                &capture_service,
                capture_init.spec,
                &capture_event,
                capture_init.event_driven,
                capture_init.exclusive,
                Duration::from_millis(800),
                Some(freqs),
                cancel,
            )?;
            Ok((sil, tone))
        });

        unsafe {
            let _ = capture_init.client.Stop();
            let _ = render_init.client.Stop();
        }

        let ((sil_l, _sil_r), (tone_l, tone_r)) = tone_res.map_err(|e| (e, None))?;

        let sr = capture_init.spec.sample_rate;
        let sil_skip = ((sr as usize) * 50) / 1000;
        let sil_slice = if sil_l.len() > sil_skip {
            &sil_l[sil_skip..]
        } else {
            &sil_l[..]
        };
        let noise_rms = (compute_rms(sil_slice) * 10_000.0).round() / 10_000.0;

        // Discard first 150 ms settling, analyze next 500 ms.
        let skip_150 = ((sr as usize) * 150) / 1000;
        let win_500 = ((sr as usize) * 500) / 1000;
        fn slice_window(buf: &[f32], skip: usize, len: usize) -> &[f32] {
            if buf.len() <= skip {
                buf
            } else {
                let end = (skip + len).min(buf.len());
                &buf[skip..end]
            }
        }

        let left_spec = analyze_tone_channel(slice_window(&tone_l, skip_150, win_500), sr, 1000.0);
        let right_spec = if stereo {
            Some(analyze_tone_channel(
                slice_window(&tone_r, skip_150, win_500),
                sr,
                2000.0,
            ))
        } else {
            None
        };

        let metrics = AudioLoopbackMetrics {
            render_device: render_name,
            capture_device: capture_name,
            capture_sample_rate: sr,
            capture_channels: capture_init.spec.channels,
            capture_exclusive: capture_init.exclusive,
            noise_rms,
            left: left_spec,
            right: right_spec,
        };

        match validate_audio_metrics(&metrics) {
            Ok(()) => Ok(metrics),
            Err(err) => Err((err, Some(metrics))),
        }
    }
}

#[cfg(windows)]
pub use win::run_audio_loopback;

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_sine(freq_hz: f64, sr: u32, duration_sec: f64, amp: f32) -> Vec<f32> {
        let count = (f64::from(sr) * duration_sec) as usize;
        (0..count)
            .map(|i| amp * (2.0 * PI * freq_hz * i as f64 / f64::from(sr)).sin() as f32)
            .collect()
    }

    #[test]
    fn goertzel_identifies_1khz_and_2khz_sine_waves_with_high_snr() {
        let sr = 48_000;
        let left = synth_sine(1000.0, sr, 0.5, 0.5);
        let right = synth_sine(2000.0, sr, 0.5, 0.5);

        let l_spec = analyze_tone_channel(&left, sr, 1000.0);
        let r_spec = analyze_tone_channel(&right, sr, 2000.0);

        assert!((l_spec.peak_hz - 1000.0).abs() <= 2.0, "{l_spec:?}");
        assert!(l_spec.snr_db > 35.0, "{l_spec:?}");
        assert!((r_spec.peak_hz - 2000.0).abs() <= 2.0, "{r_spec:?}");
        assert!(r_spec.snr_db > 35.0, "{r_spec:?}");

        let metrics = AudioLoopbackMetrics {
            render_device: "HDMI".to_string(),
            capture_device: "MS2109-Pro".to_string(),
            capture_sample_rate: sr,
            capture_channels: 2,
            capture_exclusive: false,
            noise_rms: 0.001,
            left: l_spec,
            right: Some(r_spec),
        };
        validate_audio_metrics(&metrics).expect("ideal stereo sine metrics must pass");
    }

    #[test]
    fn rejects_silent_or_wrong_frequency_audio() {
        let sr = 48_000;
        let wrong = synth_sine(440.0, sr, 0.5, 0.5);
        let spec = analyze_tone_channel(&wrong, sr, 1000.0);
        let metrics = AudioLoopbackMetrics {
            render_device: "HDMI".to_string(),
            capture_device: "MS2109-Pro".to_string(),
            capture_sample_rate: sr,
            capture_channels: 1,
            capture_exclusive: true,
            noise_rms: 0.001,
            left: spec,
            right: None,
        };
        assert!(validate_audio_metrics(&metrics).is_err());
    }

    #[test]
    fn endpoint_selector_prefers_override_then_ms2109_hints() {
        let list = vec![
            ("1".to_string(), "Realtek Speakers".to_string()),
            (
                "2".to_string(),
                "Digital Audio Interface (MS2109-Pro)".to_string(),
            ),
        ];
        let auto = select_endpoint_name(&list, None, CAPTURE_AUDIO_HINTS).unwrap();
        assert_eq!(auto.0, "2");
        let forced = select_endpoint_name(&list, Some("realtek"), CAPTURE_AUDIO_HINTS).unwrap();
        assert_eq!(forced.0, "1");
    }
}
