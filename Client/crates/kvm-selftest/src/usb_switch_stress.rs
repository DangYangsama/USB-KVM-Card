//! Stage 4 (`T08`–`T11`): PER USB cold-switch state machine verification, 1 GiB unbuffered
//! streaming write/read integrity stress test (`FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`),
//! safe volume dismount (`FSCTL_LOCK_VOLUME` + `FSCTL_DISMOUNT_VOLUME`), Slave VBUS loss/reject
//! protection, `U8 (LM73100)` reverse-current blocking check, and Type-C flip verification.

use std::alloc::{alloc, dealloc, Layout};
use std::slice;

use serde::Serialize;

/// Marker file required in the root of the dedicated PER test drive (`KVM_TEST`).
pub const TEST_DRIVE_MARKER: &str = ".kvm-test-drive-marker";
/// Expected recommended volume label for the dedicated PER test drive.
pub const RECOMMENDED_VOLUME_LABEL: &str = "KVM_TEST";
/// Temporary file written during unbuffered 1 GiB stress testing.
pub const STRESS_TEMP_FILENAME: &str = "_kvm_selftest_1g.tmp";

/// 4 MiB streaming chunk size (exact multiple of 4096-byte sector alignment, keeping RAM < 20 MB).
pub const CHUNK_SIZE_BYTES: usize = 4 * 1024 * 1024;
/// Sector alignment required by `FILE_FLAG_NO_BUFFERING`.
pub const SECTOR_ALIGN: usize = 4096;

/// Configuration thresholds for the PER USB stress test.
#[derive(Debug, Clone, Copy)]
pub struct UsbStressConfig {
    pub size_mib: u64,
    pub min_write_mbps: f64,
    pub min_read_mbps: f64,
}

/// Exact mismatch report when any byte fails byte-for-byte read-back verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ByteMismatch {
    pub offset: u64,
    pub expected: u8,
    pub actual: u8,
}

/// Metrics recorded for `T08` (Master 1 GiB) and `T10` (Slave 1 GiB).
#[derive(Debug, Clone, Serialize)]
pub struct UsbStressMetrics {
    pub side: String,
    pub drive_letter: String,
    pub parent_hub: String,
    pub speed: String,
    pub size_mib: u64,
    pub write_mbps: f64,
    pub read_mbps: f64,
    pub write_crc32c: String,
    pub read_crc32c: String,
    pub bit_errors: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_mismatch: Option<ByteMismatch>,
}

/// Metrics recorded for `T11` (Slave VBUS drop, reject, U8 reverse-block, and Type-C flip).
#[derive(Debug, Clone, Serialize)]
pub struct VbusProtectionMetrics {
    pub vbus_lost_event_ok: bool,
    pub controlled_disappeared_ok: bool,
    pub reject_no_slave_vbus_ok: bool,
    pub u8_reverse_block_ok: bool,
    pub master_re_enum_ok: bool,
    pub type_c_flip_replug_ok: bool,
}

/// Page/sector-aligned heap buffer suitable for Windows `FILE_FLAG_NO_BUFFERING` I/O.
pub struct AlignedBuffer {
    ptr: *mut u8,
    layout: Layout,
}

impl AlignedBuffer {
    pub fn new(len: usize, align: usize) -> Result<Self, String> {
        if len == 0 || !len.is_multiple_of(align) || !align.is_power_of_two() {
            return Err(format!(
                "AlignedBuffer size ({len}) must be a non-zero multiple of power-of-two align ({align})"
            ));
        }
        let layout = Layout::from_size_align(len, align)
            .map_err(|e| format!("Invalid AlignedBuffer layout: {e}"))?;
        // SAFETY: `layout.size() > 0`.
        let ptr = unsafe { alloc(layout) };
        if ptr.is_null() {
            return Err("Out of memory allocating aligned I/O buffer".to_string());
        }
        Ok(Self { ptr, layout })
    }

    #[cfg(test)]
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: allocated for `self.layout.size()` bytes and initialized before reading.
        unsafe { slice::from_raw_parts(self.ptr, self.layout.size()) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: exclusively borrowed via `&mut self`.
        unsafe { slice::from_raw_parts_mut(self.ptr, self.layout.size()) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        // SAFETY: matches `alloc(self.layout)`.
        unsafe { dealloc(self.ptr, self.layout) };
    }
}

/// High-entropy deterministic SplitMix64 stream generator (incompressible payload to stress
/// high-speed USB 480 Mbps differential pairs against ISI/crosstalk).
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Fills `buf` (whose length must be a multiple of 8 bytes) with pseudo-random bytes.
    pub fn fill_bytes(&mut self, buf: &mut [u8]) {
        let (chunks, rem) = buf.as_chunks_mut::<8>();
        for chunk in chunks {
            *chunk = self.next_u64().to_le_bytes();
        }
        if !rem.is_empty() {
            let tail = self.next_u64().to_le_bytes();
            rem.copy_from_slice(&tail[..rem.len()]);
        }
    }
}

/// Pure Castagnoli CRC32C incremental checksum (polynomial `0x82F63B78`).
pub fn crc32c_update(crc: u32, data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut v = i as u32;
            for _ in 0..8 {
                if (v & 1) != 0 {
                    v = (v >> 1) ^ 0x82F6_3B78;
                } else {
                    v >>= 1;
                }
            }
            *slot = v;
        }
        t
    });

    let mut acc = !crc;
    for &b in data {
        let idx = ((acc ^ u32::from(b)) & 0xFF) as usize;
        acc = (acc >> 8) ^ table[idx];
    }
    !acc
}

/// Compares `expected` and `actual` byte-for-byte, returning `(first_mismatch, total_bit_errors)`.
pub fn verify_chunk_exact(
    expected: &[u8],
    actual: &[u8],
    chunk_base_offset: u64,
) -> (Option<ByteMismatch>, u64) {
    if expected == actual {
        return (None, 0);
    }
    let mut first = None;
    let mut bit_errors = 0u64;
    for (i, (&exp, &act)) in expected.iter().zip(actual.iter()).enumerate() {
        let diff = exp ^ act;
        if diff != 0 {
            if first.is_none() {
                first = Some(ByteMismatch {
                    offset: chunk_base_offset + i as u64,
                    expected: exp,
                    actual: act,
                });
            }
            bit_errors += u64::from(diff.count_ones());
        }
    }
    (first, bit_errors)
}

#[cfg(windows)]
mod win {
    use std::ffi::{OsStr, OsString};
    use std::io::{self, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use kvm_core::protocol::{
        self, Reply, UsbSwitchError, UsbSwitchMode, UsbSwitchPhase, UsbSwitchStatus,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, DeleteFileW, FlushFileBuffers, GetDriveTypeW, GetLogicalDrives,
        GetVolumeInformationW, ReadFile, WriteFile, CREATE_ALWAYS, FILE_FLAG_NO_BUFFERING,
        FILE_FLAG_SEQUENTIAL_SCAN, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use crate::ctrl_hid::CtrlHid;
    use crate::usb_tree::{
        is_controlled_present, is_usb_device_present, resolve_drive_usb_location, DriveUsbLocation,
    };

    use super::{
        crc32c_update, verify_chunk_exact, AlignedBuffer, ByteMismatch, SplitMix64,
        UsbStressConfig, UsbStressMetrics, VbusProtectionMetrics, CHUNK_SIZE_BYTES,
        RECOMMENDED_VOLUME_LABEL, SECTOR_ALIGN, STRESS_TEMP_FILENAME, TEST_DRIVE_MARKER,
    };

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
    const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct FileHandle(HANDLE);

    impl Drop for FileHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// Scans all present Windows drive letters for the marked PER test drive (`.kvm-test-drive-marker`)
    /// attached strictly to `expected_hub`.
    pub fn find_marked_test_drive(
        expected_hub: Option<&str>,
    ) -> Option<(DriveUsbLocation, String)> {
        let mask = unsafe { GetLogicalDrives() };
        for bit in 0..26u32 {
            if (mask & (1u32 << bit)) == 0 {
                continue;
            }
            let letter = (b'A' + bit as u8) as char;
            let root = format!("{letter}:\\");
            let root_w = to_wide(&root);
            let dtype = unsafe { GetDriveTypeW(root_w.as_ptr()) };
            if dtype != DRIVE_REMOVABLE && dtype != DRIVE_FIXED {
                continue;
            }
            let marker = PathBuf::from(&root).join(TEST_DRIVE_MARKER);
            if !marker.is_file() {
                continue;
            }

            let mut vol_name_buf = [0u16; 128];
            let label = unsafe {
                if GetVolumeInformationW(
                    root_w.as_ptr(),
                    vol_name_buf.as_mut_ptr(),
                    vol_name_buf.len() as u32,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    0,
                ) != 0
                {
                    let len = vol_name_buf
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(vol_name_buf.len());
                    OsString::from_wide(&vol_name_buf[..len])
                        .to_string_lossy()
                        .into_owned()
                } else {
                    String::new()
                }
            };

            if let Ok(loc) = resolve_drive_usb_location(letter) {
                if let Some(hub) = expected_hub {
                    if !loc.parent_hub.eq_ignore_ascii_case(hub) {
                        continue;
                    }
                }
                return Some((loc, label));
            }
        }
        None
    }

    fn wait_for_marked_drive_on_hub(
        expected_hub: &str,
        timeout: Duration,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(DriveUsbLocation, String), String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err("Interrupted by user".to_string());
            }
            if let Some(found) = find_marked_test_drive(Some(expected_hub)) {
                return Ok(found);
            }
            thread::sleep(Duration::from_millis(200));
        }
        // Check if the drive appeared under a *different* hub so the diagnostic is crystal clear.
        if let Some((wrong_loc, _)) = find_marked_test_drive(None) {
            return Err(format!(
                "Marked test drive {}: enumerated under hub {} instead of expected hub {expected_hub}",
                wrong_loc.drive_letter, wrong_loc.parent_hub
            ));
        }
        Err(format!(
            "Marked test drive (with {TEST_DRIVE_MARKER}) did not enumerate under hub {expected_hub} within {timeout:?}"
        ))
    }

    fn safe_dismount_volume(drive_letter: char) -> Result<(), String> {
        let vol_path = format!(r"\\.\{drive_letter}:");
        let wide = to_wide(&vol_path);
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(format!(
                "Failed to open volume {vol_path} for safe dismount: {}",
                io::Error::last_os_error()
            ));
        }
        let _guard = FileHandle(raw);

        let mut locked = false;
        let mut bytes_ret = 0u32;
        for _ in 0..8 {
            let ok = unsafe {
                DeviceIoControl(
                    raw,
                    FSCTL_LOCK_VOLUME,
                    ptr::null(),
                    0,
                    ptr::null_mut(),
                    0,
                    &mut bytes_ret,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                locked = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }

        let dismount_ok = unsafe {
            DeviceIoControl(
                raw,
                FSCTL_DISMOUNT_VOLUME,
                ptr::null(),
                0,
                ptr::null_mut(),
                0,
                &mut bytes_ret,
                ptr::null_mut(),
            )
        };
        if !locked && dismount_ok == 0 {
            return Err(format!(
                "FSCTL_LOCK_VOLUME / FSCTL_DISMOUNT_VOLUME failed on {vol_path}: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn delete_temp_file(path: &str) {
        let wide = to_wide(path);
        unsafe {
            DeleteFileW(wide.as_ptr());
        }
    }

    /// Executes unbuffered streaming write (`FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH`) +
    /// byte-for-byte unbuffered read-back verification (`FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN`)
    /// + cleanup + safe volume dismount.
    #[allow(clippy::result_large_err)]
    fn run_unbuffered_stress_io(
        side: &str,
        loc: &DriveUsbLocation,
        cfg: UsbStressConfig,
        active_temp_file: &Arc<Mutex<Option<String>>>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<UsbStressMetrics, (String, Option<UsbStressMetrics>)> {
        let total_bytes = cfg.size_mib * 1024 * 1024;
        if total_bytes == 0 || !total_bytes.is_multiple_of(SECTOR_ALIGN as u64) {
            return Err((
                format!("Invalid --usb-size-mb {} (must be >= 1)", cfg.size_mib),
                None,
            ));
        }

        let temp_path = format!(r"\\?\{}:\{}", loc.drive_letter, STRESS_TEMP_FILENAME);
        let temp_wide = to_wide(&temp_path);

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xA5A5_5A5A_1234_5678)
            ^ (u64::from(loc.physical_drive_number) << 32);

        let mut write_buf =
            AlignedBuffer::new(CHUNK_SIZE_BYTES, SECTOR_ALIGN).map_err(|e| (e, None))?;
        let mut read_buf =
            AlignedBuffer::new(CHUNK_SIZE_BYTES, SECTOR_ALIGN).map_err(|e| (e, None))?;
        let mut expect_buf =
            AlignedBuffer::new(CHUNK_SIZE_BYTES, SECTOR_ALIGN).map_err(|e| (e, None))?;

        // Track temp file so Ctrl+C removes any partial file.
        if let Ok(mut slot) = active_temp_file.lock() {
            *slot = Some(temp_path.clone());
        }

        // --- WRITE PHASE ---
        let mut write_prng = SplitMix64::new(seed);
        let mut write_crc = 0u32;
        let write_start = Instant::now();
        {
            let raw_w = unsafe {
                CreateFileW(
                    temp_wide.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    ptr::null(),
                    CREATE_ALWAYS,
                    FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
                    ptr::null_mut(),
                )
            };
            if raw_w == INVALID_HANDLE_VALUE || raw_w.is_null() {
                let err = io::Error::last_os_error();
                return Err((
                    format!("CreateFileW(WRITE, NO_BUFFERING) failed on {temp_path}: {err}"),
                    None,
                ));
            }
            let _fh = FileHandle(raw_w);

            let mut written_total = 0u64;
            while written_total < total_bytes {
                if cancel.load(Ordering::Relaxed) {
                    drop(_fh);
                    delete_temp_file(&temp_path);
                    return Err(("Interrupted by user".to_string(), None));
                }
                let remaining = (total_bytes - written_total) as usize;
                let chunk_len = remaining.min(CHUNK_SIZE_BYTES);
                let slice_mut = &mut write_buf.as_mut_slice()[..chunk_len];
                write_prng.fill_bytes(slice_mut);
                write_crc = crc32c_update(write_crc, slice_mut);

                let mut written_now = 0u32;
                let ok = unsafe {
                    WriteFile(
                        raw_w,
                        slice_mut.as_ptr(),
                        chunk_len as u32,
                        &mut written_now,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || written_now as usize != chunk_len {
                    let err = io::Error::last_os_error();
                    drop(_fh);
                    delete_temp_file(&temp_path);
                    return Err((
                        format!(
                            "[{side}] WriteFile error at offset {written_total} bytes (possible disconnect/voltage droop): {err}"
                        ),
                        None,
                    ));
                }
                written_total += chunk_len as u64;
                let mb_done = written_total as f64 / (1024.0 * 1024.0);
                let mbps = mb_done / write_start.elapsed().as_secs_f64().max(0.001);
                print!(
                    "\r  [{side}] Write {mb_done:>6.1} / {:>6.1} MiB ({mbps:>5.1} MB/s)   ",
                    cfg.size_mib as f64
                );
                let _ = io::stdout().flush();
            }

            if unsafe { FlushFileBuffers(raw_w) } == 0 {
                let err = io::Error::last_os_error();
                drop(_fh);
                delete_temp_file(&temp_path);
                return Err((format!("[{side}] FlushFileBuffers failed: {err}"), None));
            }
        }
        let write_elapsed = write_start.elapsed().as_secs_f64().max(0.001);
        let write_mbps = (total_bytes as f64 / (1024.0 * 1024.0)) / write_elapsed;
        println!(
            "\r  [{side}] Write DONE: {} MiB in {:.2}s ({write_mbps:.2} MB/s, CRC32C={write_crc:08X})      ",
            cfg.size_mib, write_elapsed
        );

        // --- READ & BYTE-FOR-BYTE VERIFY PHASE ---
        let mut verify_prng = SplitMix64::new(seed);
        let mut read_crc = 0u32;
        let mut total_bit_errors = 0u64;
        let mut first_mismatch: Option<ByteMismatch> = None;
        let read_start = Instant::now();
        {
            let raw_r = unsafe {
                CreateFileW(
                    temp_wide.as_ptr(),
                    GENERIC_READ,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN,
                    ptr::null_mut(),
                )
            };
            if raw_r == INVALID_HANDLE_VALUE || raw_r.is_null() {
                let err = io::Error::last_os_error();
                delete_temp_file(&temp_path);
                return Err((
                    format!("CreateFileW(READ, NO_BUFFERING) failed on {temp_path}: {err}"),
                    None,
                ));
            }
            let _fh = FileHandle(raw_r);

            let mut read_total = 0u64;
            while read_total < total_bytes {
                if cancel.load(Ordering::Relaxed) {
                    drop(_fh);
                    delete_temp_file(&temp_path);
                    return Err(("Interrupted by user".to_string(), None));
                }
                let remaining = (total_bytes - read_total) as usize;
                let chunk_len = remaining.min(CHUNK_SIZE_BYTES);
                let actual_slice = &mut read_buf.as_mut_slice()[..chunk_len];

                let mut read_now = 0u32;
                let ok = unsafe {
                    ReadFile(
                        raw_r,
                        actual_slice.as_mut_ptr(),
                        chunk_len as u32,
                        &mut read_now,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || read_now as usize != chunk_len {
                    let err = io::Error::last_os_error();
                    drop(_fh);
                    delete_temp_file(&temp_path);
                    return Err((
                        format!(
                            "[{side}] ReadFile error at offset {read_total} bytes (possible disconnect/I/O error): {err}"
                        ),
                        None,
                    ));
                }

                let expected_slice = &mut expect_buf.as_mut_slice()[..chunk_len];
                verify_prng.fill_bytes(expected_slice);
                read_crc = crc32c_update(read_crc, actual_slice);

                let (mismatch, bits) = verify_chunk_exact(expected_slice, actual_slice, read_total);
                if bits > 0 {
                    total_bit_errors += bits;
                    if first_mismatch.is_none() {
                        first_mismatch = mismatch;
                    }
                    // Fail fast once any byte corruption is confirmed.
                    break;
                }

                read_total += chunk_len as u64;
                let mb_done = read_total as f64 / (1024.0 * 1024.0);
                let mbps = mb_done / read_start.elapsed().as_secs_f64().max(0.001);
                print!(
                    "\r  [{side}] Read  {mb_done:>6.1} / {:>6.1} MiB ({mbps:>5.1} MB/s)   ",
                    cfg.size_mib as f64
                );
                let _ = io::stdout().flush();
            }
        }
        let read_elapsed = read_start.elapsed().as_secs_f64().max(0.001);
        let read_mbps = (total_bytes as f64 / (1024.0 * 1024.0)) / read_elapsed;
        println!(
            "\r  [{side}] Read  DONE: {} MiB in {:.2}s ({read_mbps:.2} MB/s, CRC32C={read_crc:08X})      ",
            cfg.size_mib, read_elapsed
        );

        // Delete temp file and clear cleanup slot.
        delete_temp_file(&temp_path);
        if let Ok(mut slot) = active_temp_file.lock() {
            *slot = None;
        }

        // Safely lock & dismount volume before cold USB switch.
        let dismount_err = safe_dismount_volume(loc.drive_letter).err();

        let metrics = UsbStressMetrics {
            side: side.to_string(),
            drive_letter: format!("{}:", loc.drive_letter),
            parent_hub: loc.parent_hub.clone(),
            speed: loc.speed.label().to_string(),
            size_mib: cfg.size_mib,
            write_mbps: (write_mbps * 100.0).round() / 100.0,
            read_mbps: (read_mbps * 100.0).round() / 100.0,
            write_crc32c: format!("{write_crc:08X}"),
            read_crc32c: format!("{read_crc:08X}"),
            bit_errors: total_bit_errors,
            first_mismatch,
        };

        let mut errs = Vec::new();
        if let Some(m) = first_mismatch {
            errs.push(format!(
                "Byte mismatch at offset {} (expected 0x{:02X}, actual 0x{:02X}, total bit_errors={total_bit_errors})",
                m.offset, m.expected, m.actual
            ));
        } else if write_crc != read_crc {
            errs.push(format!(
                "CRC32C mismatch (write={write_crc:08X}, read={read_crc:08X})"
            ));
        }
        if write_mbps < cfg.min_write_mbps {
            errs.push(format!(
                "Sustained write {write_mbps:.2} MB/s < threshold {:.2} MB/s",
                cfg.min_write_mbps
            ));
        }
        if read_mbps < cfg.min_read_mbps {
            errs.push(format!(
                "Sustained read {read_mbps:.2} MB/s < threshold {:.2} MB/s",
                cfg.min_read_mbps
            ));
        }
        if let Some(de) = dismount_err {
            errs.push(format!("Safe volume dismount warning: {de}"));
        }

        if errs.is_empty() {
            Ok(metrics)
        } else {
            Err((errs.join("; "), Some(metrics)))
        }
    }

    /// Runs `T08` (PER switch to Master + hub/speed verify + 1 GiB unbuffered stress + safe dismount).
    #[allow(clippy::result_large_err)]
    pub fn run_t08_master_stress(
        ctrl: &CtrlHid,
        master_hub: &str,
        cfg: UsbStressConfig,
        active_temp_file: &Arc<Mutex<Option<String>>>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(UsbStressMetrics, String), (String, Option<UsbStressMetrics>)> {
        let st = ctrl
            .switch_usb_and_wait_idle(UsbSwitchMode::Controller, Duration::from_secs(3))
            .map_err(|e| (e, None))?;
        if !(st.master_power
            && !st.slave_power
            && !st.select
            && !st.enable
            && st.last_error == UsbSwitchError::None)
        {
            return Err((
                format!(
                    "Unexpected Master switch telemetry: master_power={}, slave_power={}, select={}, enable={}, last_error={:?}",
                    st.master_power, st.slave_power, st.select, st.enable, st.last_error
                ),
                None,
            ));
        }

        let (loc, label) = wait_for_marked_drive_on_hub(master_hub, Duration::from_secs(8), cancel)
            .map_err(|e| (e, None))?;
        if !label.is_empty() && !label.eq_ignore_ascii_case(RECOMMENDED_VOLUME_LABEL) {
            println!(
                "  [Note] Test drive {}: volume label is {:?} (recommended {:?})",
                loc.drive_letter, label, RECOMMENDED_VOLUME_LABEL
            );
        }
        if !loc.speed.is_high_speed_or_faster() {
            return Err((
                format!(
                    "Master PER drive {}: negotiated {} instead of High-Speed (480 Mbps)",
                    loc.drive_letter,
                    loc.speed.label()
                ),
                None,
            ));
        }
        let usb_id = loc.usb_instance_id.clone();
        let metrics = run_unbuffered_stress_io("Master", &loc, cfg, active_temp_file, cancel)?;
        Ok((metrics, usb_id))
    }

    /// Runs `T09` (PER switch to Disconnected + verify power/OE# isolated and disk disappears within 3 s).
    pub fn run_t09_disconnected_isolation(
        ctrl: &CtrlHid,
        last_usb_disk_id: Option<&str>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<String, String> {
        let st =
            ctrl.switch_usb_and_wait_idle(UsbSwitchMode::Disconnected, Duration::from_secs(3))?;
        if !(!st.power && !st.master_power && !st.slave_power && st.enable) {
            return Err(format!(
                "Unexpected Disconnected telemetry: power={}, master_power={}, slave_power={}, enable(OE#)={}",
                st.power, st.master_power, st.slave_power, st.enable
            ));
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err("Interrupted by user".to_string());
            }
            let drive_gone = find_marked_test_drive(None).is_none();
            let disk_gone = last_usb_disk_id
                .map(|id| !is_usb_device_present(id))
                .unwrap_or(true);
            if drive_gone && disk_gone {
                return Ok(
                    "PER isolated (power=0, master_power=0, slave_power=0, OE#=1) and USB drive vanished cleanly"
                        .to_string(),
                );
            }
            thread::sleep(Duration::from_millis(120));
        }

        Err(
            "Test USB drive remained visible in Windows >3 s after switching to Disconnected (U6/U8 or U4 OE# failed to isolate)"
                .to_string(),
        )
    }

    /// Runs `T10` (PER switch to Slave + hub/speed verify + 1 GiB unbuffered stress + safe dismount).
    #[allow(clippy::result_large_err)]
    pub fn run_t10_slave_stress(
        ctrl: &CtrlHid,
        slave_hub: &str,
        cfg: UsbStressConfig,
        active_temp_file: &Arc<Mutex<Option<String>>>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(UsbStressMetrics, String), (String, Option<UsbStressMetrics>)> {
        let st = ctrl
            .switch_usb_and_wait_idle(UsbSwitchMode::Controlled, Duration::from_secs(3))
            .map_err(|e| (e, None))?;
        if !(!st.master_power
            && st.slave_power
            && st.select
            && !st.enable
            && st.slave_vbus_present
            && st.last_error == UsbSwitchError::None)
        {
            return Err((
                format!(
                    "Unexpected Slave switch telemetry: master_power={}, slave_power={}, select={}, enable={}, slave_vbus={}, last_error={:?}",
                    st.master_power,
                    st.slave_power,
                    st.select,
                    st.enable,
                    st.slave_vbus_present,
                    st.last_error
                ),
                None,
            ));
        }

        let (loc, _) = wait_for_marked_drive_on_hub(slave_hub, Duration::from_secs(8), cancel)
            .map_err(|e| (e, None))?;
        if !loc.speed.is_high_speed_or_faster() {
            return Err((
                format!(
                    "Slave PER drive {}: negotiated {} instead of High-Speed (480 Mbps)",
                    loc.drive_letter,
                    loc.speed.label()
                ),
                None,
            ));
        }
        let usb_id = loc.usb_instance_id.clone();
        let metrics = run_unbuffered_stress_io("Slave", &loc, cfg, active_temp_file, cancel)?;
        Ok((metrics, usb_id))
    }

    /// Runs `T11` (Steps 4.4–4.7: Slave unplug VBUS loss, reject switch, `U8` reverse-current
    /// blocking check, and Type-C flip re-plug verification).
    pub fn run_t11_vbus_protection_and_u8_check(
        ctrl: &CtrlHid,
        master_hub: &str,
        slave_hub: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<VbusProtectionMetrics, (String, Option<VbusProtectionMetrics>)> {
        let mut metrics = VbusProtectionMetrics {
            vbus_lost_event_ok: false,
            controlled_disappeared_ok: false,
            reject_no_slave_vbus_ok: false,
            u8_reverse_block_ok: false,
            master_re_enum_ok: false,
            type_c_flip_replug_ok: false,
        };

        // Ensure PER is currently routed to Slave before asking operator to unplug Slave cable.
        let current = ctrl
            .query_usb_switch(Duration::from_millis(500))
            .map_err(|e| (e, Some(metrics.clone())))?
            .status;
        if current.mode() != UsbSwitchMode::Controlled {
            let st = ctrl
                .switch_usb_and_wait_idle(UsbSwitchMode::Controlled, Duration::from_secs(3))
                .map_err(|e| (e, Some(metrics.clone())))?;
            if st.mode() != UsbSwitchMode::Controlled {
                return Err((
                    format!("Failed to route PER to Slave before T11 unplug test: {st:?}"),
                    Some(metrics),
                ));
            }
            thread::sleep(Duration::from_millis(500));
        }

        // --- Step 4.4: Prompt operator to unplug Slave USB cable ---
        println!();
        println!(
            "  >>> [人工操作 1/2] 请立即拔掉 Slave USB 线 (测试盘当前位于 Slave 侧，超时 30s)..."
        );
        ctrl.drain_stale();

        let unplug_deadline = Instant::now() + Duration::from_secs(30);
        let mut vbus_lost_status: Option<UsbSwitchStatus> = None;
        let mut next_poll = Instant::now() + Duration::from_millis(500);
        while Instant::now() < unplug_deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err(("Interrupted by user".to_string(), Some(metrics)));
            }
            if let Ok(Some((Reply::UsbSwitch(st), _))) = ctrl.read_reply(Duration::from_millis(50))
            {
                if !st.slave_vbus_present
                    && st.mode() == UsbSwitchMode::Disconnected
                    && !st.slave_power
                    && st.enable
                    && st.last_error == UsbSwitchError::SlaveVbusLost
                {
                    vbus_lost_status = Some(st);
                    break;
                }
            }
            if Instant::now() >= next_poll {
                let _ = ctrl.send(protocol::query_usb_switch());
                next_poll = Instant::now() + Duration::from_millis(400);
            }
        }
        if vbus_lost_status.is_none() {
            return Err((
                "Timed out waiting for SLV_VBUS_LOST (3) auto-disconnect after unplugging Slave USB cable"
                    .to_string(),
                Some(metrics),
            ));
        }
        metrics.vbus_lost_event_ok = true;

        // Verify 413D:2108 and test drive disappeared from Windows.
        let vanish_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < vanish_deadline {
            if !is_controlled_present(None) && find_marked_test_drive(None).is_none() {
                metrics.controlled_disappeared_ok = true;
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
        if !metrics.controlled_disappeared_ok {
            return Err((
                "413D:2108 or PER drive did not disappear after unplugging Slave USB cable"
                    .to_string(),
                Some(metrics),
            ));
        }

        // --- Step 4.5: Attempt switch to Slave while unplugged -> must reject with NO_SLAVE_VBUS (1) ---
        ctrl.drain_stale();
        ctrl.send(protocol::usb_switch(UsbSwitchMode::Controlled))
            .map_err(|e| (e, Some(metrics.clone())))?;
        let reject_st = ctrl
            .wait_for_reply(Duration::from_secs(2), |reply, _| match reply {
                Reply::UsbSwitch(st) if st.last_error == UsbSwitchError::NoSlaveVbus => Some(st),
                _ => None,
            })
            .or_else(|_| {
                ctrl.query_usb_switch(Duration::from_millis(500))
                    .map(|r| r.status)
            })
            .map_err(|e| (e, Some(metrics.clone())))?;

        if reject_st.last_error != UsbSwitchError::NoSlaveVbus
            || reject_st.mode() != UsbSwitchMode::Disconnected
            || reject_st.slave_power
        {
            return Err((
                format!(
                    "Firmware did not properly reject Slave switch while Slave unplugged: {reject_st:?}"
                ),
                Some(metrics),
            ));
        }
        metrics.reject_no_slave_vbus_ok = true;

        // --- Step 4.6: CRITICAL U8 (LM73100) Reverse-Current Blocking Verification ---
        // Keep Slave UNPLUGGED, switch PER to Master (PER_VBUS = 5V), wait 500 ms, check PB4!
        let master_st = ctrl
            .switch_usb_and_wait_idle(UsbSwitchMode::Controller, Duration::from_secs(3))
            .map_err(|e| (e, Some(metrics.clone())))?;
        if !master_st.master_power || master_st.slave_power {
            return Err((
                format!("Failed to power Master PER during U8 reverse-block test: {master_st:?}"),
                Some(metrics),
            ));
        }
        thread::sleep(Duration::from_millis(500));
        let post_st = ctrl
            .query_usb_switch(Duration::from_millis(500))
            .map_err(|e| (e, Some(metrics.clone())))?
            .status;
        if post_st.slave_vbus_present {
            return Err((
                "CRITICAL: U8 (LM73100) 反向防倒灌失效! Slave 线仍处于拔出状态，切至 Master (PER_VBUS=5V) 后检测到 slave_vbus_present=true，请立即断电检修 U8，切勿双机混插!"
                    .to_string(),
                Some(metrics),
            ));
        }
        metrics.u8_reverse_block_ok = true;

        // Confirm test drive enumerates cleanly back on Master hub.
        if wait_for_marked_drive_on_hub(master_hub, Duration::from_secs(8), cancel).is_err() {
            return Err((
                "Marked test drive did not re-enumerate on ParentHub_Master during Step 4.6"
                    .to_string(),
                Some(metrics),
            ));
        }
        metrics.master_re_enum_ok = true;

        // --- Step 4.7: Prompt operator to flip and re-plug Slave USB-C cable ---
        println!(
            "  >>> [人工操作 2/2] 请将 Slave USB-C 线翻面插回 (验证正反面 CC/D+D- 与 VBUS 恢复，超时 30s)..."
        );
        let replug_deadline = Instant::now() + Duration::from_secs(30);
        let mut vbus_restored = false;
        let mut controlled_online = false;

        while Instant::now() < replug_deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err(("Interrupted by user".to_string(), Some(metrics)));
            }
            if !vbus_restored {
                if let Ok(r) = ctrl.query_usb_switch(Duration::from_millis(300)) {
                    if r.status.slave_vbus_present && r.status.phase == UsbSwitchPhase::Idle {
                        vbus_restored = true;
                    }
                }
            }
            if vbus_restored && is_controlled_present(Some(slave_hub)) {
                controlled_online = true;
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }

        if !vbus_restored || !controlled_online {
            return Err((
                format!(
                    "Slave Type-C flip re-plug verification failed within 30 s (slave_vbus_present={vbus_restored}, 413D:2108_on_slave_hub={controlled_online})"
                ),
                Some(metrics),
            ));
        }
        metrics.type_c_flip_replug_ok = true;
        Ok(metrics)
    }
}

#[cfg(windows)]
pub use win::{
    find_marked_test_drive, run_t08_master_stress, run_t09_disconnected_isolation,
    run_t10_slave_stress, run_t11_vbus_protection_and_u8_check,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_buffer_respects_4k_alignment_and_roundtrips_prng() {
        let mut a = AlignedBuffer::new(16 * 1024, SECTOR_ALIGN).expect("alloc a");
        let mut b = AlignedBuffer::new(16 * 1024, SECTOR_ALIGN).expect("alloc b");
        assert_eq!((a.as_slice().as_ptr() as usize) % SECTOR_ALIGN, 0);

        let mut g1 = SplitMix64::new(0xDEAD_BEEF_CAFE_BABE);
        let mut g2 = SplitMix64::new(0xDEAD_BEEF_CAFE_BABE);
        g1.fill_bytes(a.as_mut_slice());
        g2.fill_bytes(b.as_mut_slice());

        assert_eq!(a.as_slice(), b.as_slice());
        assert_eq!(
            crc32c_update(0, a.as_slice()),
            crc32c_update(0, b.as_slice())
        );
        assert_eq!(
            verify_chunk_exact(a.as_slice(), b.as_slice(), 4096),
            (None, 0)
        );

        // Flip 2 bits in one byte and confirm exact offset + bit error count.
        b.as_mut_slice()[123] ^= 0b0010_0100;
        let (mismatch, bits) = verify_chunk_exact(a.as_slice(), b.as_slice(), 4096);
        assert_eq!(bits, 2);
        let m = mismatch.expect("mismatch reported");
        assert_eq!(m.offset, 4096 + 123);
        assert_eq!(m.expected, a.as_slice()[123]);
        assert_eq!(m.actual, b.as_slice()[123]);
    }

    #[test]
    fn crc32c_matches_standard_check_vector() {
        // RFC 3720 / iSCSI standard check value for ASCII "123456789" is 0xE3069283.
        assert_eq!(crc32c_update(0, b"123456789"), 0xE306_9283);
    }
}
