//! Optional UART1 (115200 8N1) serial probe to verify `PA9` boot banner `"start"` across MCU reset.

#[cfg(windows)]
use std::time::{Duration, Instant};

/// Normalizes a Windows COM port identifier (e.g. `"COM5"` or `"com12"`) into a Win32 device path
/// (`"\\\\.\\COM5"`), which works reliably for both COM1–COM9 and COM10+.
pub fn normalize_com_port_path(port: &str) -> String {
    let trimmed = port.trim();
    if trimmed.starts_with(r"\\.\") {
        trimmed.to_string()
    } else {
        format!(r"\\.\{}", trimmed.to_ascii_uppercase())
    }
}

/// Returns true if the captured UART1 stream contains the firmware's `"start"` boot banner.
/// (`Firmware/src/board.c` prints `"start\n"` immediately after `UART1_DefInit()`.)
pub fn contains_boot_banner(captured: &[u8]) -> bool {
    let text = String::from_utf8_lossy(captured);
    text.lines().any(|line| line.trim() == "start")
        || text.contains("start\n")
        || text.contains("start\r")
}

#[cfg(windows)]
pub struct SerialProbe {
    port_label: String,
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl SerialProbe {
    /// Opens a Windows COM port configured to `115200 8N1` with non-blocking short read timeouts.
    pub fn open(port: &str) -> Result<Self, String> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;
        use windows_sys::Win32::Devices::Communication::{
            GetCommState, PurgeComm, SetCommState, SetCommTimeouts, COMMTIMEOUTS, DCB, NOPARITY,
            ONESTOPBIT, PURGE_RXABORT, PURGE_RXCLEAR, PURGE_TXABORT, PURGE_TXCLEAR,
        };
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
        };

        let path = normalize_com_port_path(port);
        let wide: Vec<u16> = OsStr::new(&path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // SAFETY: `wide` is null-terminated UTF-16; handle is closed on error or Drop.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            let err = std::io::Error::last_os_error();
            return Err(format!("Failed to open UART port {port} ({path}): {err}"));
        }

        let init_res = (|| -> Result<(), String> {
            let mut dcb: DCB = unsafe { std::mem::zeroed() };
            dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
            // SAFETY: `handle` is an open COM port handle.
            if unsafe { GetCommState(handle, &mut dcb) } == 0 {
                return Err(format!(
                    "GetCommState failed on {port}: {}",
                    std::io::Error::last_os_error()
                ));
            }
            dcb.BaudRate = 115_200;
            dcb.ByteSize = 8;
            dcb.Parity = NOPARITY;
            dcb.StopBits = ONESTOPBIT;
            // Enable binary mode (bit 0) and disable parity/flow control bits.
            dcb._bitfield = 0x0001;
            if unsafe { SetCommState(handle, &dcb) } == 0 {
                return Err(format!(
                    "SetCommState(115200 8N1) failed on {port}: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let timeouts = COMMTIMEOUTS {
                ReadIntervalTimeout: 20,
                ReadTotalTimeoutMultiplier: 0,
                ReadTotalTimeoutConstant: 50,
                WriteTotalTimeoutMultiplier: 0,
                WriteTotalTimeoutConstant: 50,
            };
            if unsafe { SetCommTimeouts(handle, &timeouts) } == 0 {
                return Err(format!(
                    "SetCommTimeouts failed on {port}: {}",
                    std::io::Error::last_os_error()
                ));
            }

            unsafe {
                PurgeComm(
                    handle,
                    PURGE_RXABORT | PURGE_RXCLEAR | PURGE_TXABORT | PURGE_TXCLEAR,
                );
            }
            Ok(())
        })();

        if let Err(err) = init_res {
            // SAFETY: closing our newly opened handle on error.
            unsafe { CloseHandle(handle) };
            return Err(err);
        }

        Ok(Self {
            port_label: port.to_string(),
            handle,
        })
    }

    /// Discards any unread bytes already sitting in the serial RX buffer.
    pub fn flush(&self) {
        use windows_sys::Win32::Devices::Communication::{PurgeComm, PURGE_RXCLEAR};
        // SAFETY: `self.handle` is valid for the lifetime of `SerialProbe`.
        unsafe {
            PurgeComm(self.handle, PURGE_RXCLEAR);
        }
    }

    /// Reads UART1 until `"start"` is observed or `timeout` elapses, returning the captured snippet.
    pub fn wait_for_boot_banner(&self, timeout: Duration) -> Result<String, String> {
        use std::ptr;
        use windows_sys::Win32::Storage::FileSystem::ReadFile;

        let deadline = Instant::now() + timeout;
        let mut buf = Vec::with_capacity(512);
        let mut chunk = [0u8; 128];

        while Instant::now() < deadline {
            let mut read_bytes = 0u32;
            // SAFETY: `chunk` is a valid writable buffer of `chunk.len()` bytes.
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    chunk.as_mut_ptr(),
                    chunk.len() as u32,
                    &mut read_bytes,
                    ptr::null_mut(),
                )
            };
            if ok != 0 && read_bytes > 0 {
                buf.extend_from_slice(&chunk[..read_bytes as usize]);
                if contains_boot_banner(&buf) {
                    return Ok(String::from_utf8_lossy(&buf).trim().to_string());
                }
            }
        }

        let captured = String::from_utf8_lossy(&buf);
        Err(format!(
            "UART1 ({}) did not receive \"start\" banner within {:?} (captured {} bytes: {:?})",
            self.port_label,
            timeout,
            buf.len(),
            captured.trim()
        ))
    }
}

#[cfg(windows)]
impl Drop for SerialProbe {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        // SAFETY: `self.handle` was created by `CreateFileW` and is closed once.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_com_paths() {
        assert_eq!(normalize_com_port_path("com5"), r"\\.\COM5");
        assert_eq!(normalize_com_port_path(" COM12 "), r"\\.\COM12");
        assert_eq!(normalize_com_port_path(r"\\.\COM3"), r"\\.\COM3");
    }

    #[test]
    fn detects_firmware_start_banner() {
        assert!(contains_boot_banner(b"start\r\n"));
        assert!(contains_boot_banner(b"\x00noise\r\nstart\nUSB init"));
        assert!(!contains_boot_banner(b"garbled\xff\xfe"));
        assert!(!contains_boot_banner(b""));
    }
}
