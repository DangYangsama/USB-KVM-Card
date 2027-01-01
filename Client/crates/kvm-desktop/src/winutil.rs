//! Clipboard reading/writing via Win32 (egui can only write text) and local-time helpers.

use std::time::Duration;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, SYSTEMTIME};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL,
};

/// Bound on clipboard size so a broken block cannot make the client scan gigabytes.
const MAX_CLIPBOARD_CHARS: usize = 1_048_576;

/// Read the clipboard as UTF-16, or `None` if empty, foreign or locked.
pub fn read_text() -> Option<String> {
    // SAFETY: every call is paired with cleanup; the pointer is read only under the lock.
    unsafe {
        if !open_clipboard() {
            return None;
        }
        let text = read_locked_clipboard();
        CloseClipboard();
        text
    }
}

/// Builds a Windows `CF_DIB` payload (`BITMAPINFOHEADER` + bottom-up 32-bit BGRA pixels).
///
/// Positive `biHeight` (bottom-up) with 32-bit `BI_RGB` guarantees 4-byte row alignment and
/// universal compatibility across Paint, Office, browsers, WeChat, Feishu, and Markdown editors.
pub fn build_dib_v3_bgra(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("screenshot dimensions are empty".to_string());
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "screenshot dimensions overflow".to_string())?;
    let expected_rgb = pixel_count
        .checked_mul(3)
        .ok_or_else(|| "screenshot buffer size overflow".to_string())?;
    if rgb.len() < expected_rgb {
        return Err(format!(
            "screenshot buffer too small ({} < {expected_rgb})",
            rgb.len()
        ));
    }
    let image_bytes = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "DIB pixel buffer size overflow".to_string())?;
    let image_bytes_u32 =
        u32::try_from(image_bytes).map_err(|_| "screenshot is too large for DIB".to_string())?;

    const HEADER_SIZE: usize = 40;
    let mut dib = Vec::with_capacity(HEADER_SIZE + image_bytes);
    // BITMAPINFOHEADER (40 bytes, little-endian)
    dib.extend_from_slice(&(HEADER_SIZE as u32).to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&image_bytes_u32.to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let row_rgb = width as usize * 3;
    for y in (0..height as usize).rev() {
        let row = &rgb[y * row_rgb..(y + 1) * row_rgb];
        for px in row.as_chunks::<3>().0 {
            dib.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
        }
    }
    Ok(dib)
}

/// Writes an RGB8 image to the Windows clipboard as `CF_DIB` and (optionally) registered `"PNG"`.
pub fn write_clipboard_image(
    width: u32,
    height: u32,
    rgb: &[u8],
    png_bytes: Option<&[u8]>,
) -> Result<(), String> {
    let dib = build_dib_v3_bgra(width, height, rgb)?;
    // SAFETY: clipboard ownership is paired with `CloseClipboard`; global blocks transferred to
    // `SetClipboardData` are never freed by us, and freed on failure.
    unsafe {
        if !open_clipboard() {
            return Err("cannot open the Windows clipboard (in use by another app)".to_string());
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return Err("cannot clear the Windows clipboard".to_string());
        }
        let dib_res = set_clipboard_bytes(u32::from(CF_DIB), &dib);
        if dib_res.is_ok() {
            if let Some(png) = png_bytes {
                // Best-effort secondary PNG format for apps that prefer lossless PNG directly.
                let png_name: [u16; 4] = [b'P' as u16, b'N' as u16, b'G' as u16, 0];
                let png_fmt = RegisterClipboardFormatW(png_name.as_ptr());
                if png_fmt != 0 {
                    let _ = set_clipboard_bytes(png_fmt, png);
                }
            }
        }
        CloseClipboard();
        dib_res
    }
}

/// Allocates a `GMEM_MOVEABLE` block, copies `bytes` into it, and hands it to `SetClipboardData`.
/// Caller must hold an open clipboard.
unsafe fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    if handle.is_null() {
        return Err("cannot allocate clipboard memory".to_string());
    }
    let ptr = GlobalLock(handle) as *mut u8;
    if ptr.is_null() {
        GlobalFree(handle);
        return Err("cannot lock clipboard memory".to_string());
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    GlobalUnlock(handle);
    if SetClipboardData(format, handle).is_null() {
        GlobalFree(handle);
        return Err("Windows rejected clipboard image data".to_string());
    }
    // Ownership passed to Windows on success; do not free `handle`.
    Ok(())
}

/// Retry briefly; clipboard managers hold it for a few ms and one failure looks spurious.
fn open_clipboard() -> bool {
    for attempt in 0..3 {
        // SAFETY: OpenClipboard(NULL) binds the clipboard to this thread; success requires Close.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    false
}

/// Read while open, capped by GlobalSize; call only between OpenClipboard and CloseClipboard.
unsafe fn read_locked_clipboard() -> Option<String> {
    let handle: HANDLE = GetClipboardData(CF_UNICODETEXT as u32);
    if handle.is_null() {
        return None;
    }
    let pointer = GlobalLock(handle) as *const u16;
    if pointer.is_null() {
        return None;
    }
    // Trust only GlobalSize: external block; a missing NUL or odd length must not over-read.
    let max_chars = (GlobalSize(handle) / std::mem::size_of::<u16>()).min(MAX_CLIPBOARD_CHARS);
    let length = utf16_length(pointer, max_chars);
    let text = if length == 0 {
        String::new()
    } else {
        let units = std::slice::from_raw_parts(pointer, length);
        String::from_utf16_lossy(units)
    };
    GlobalUnlock(handle);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Length up to `max_chars`; caller guarantees `pointer` is readable for that many `u16`.
unsafe fn utf16_length(pointer: *const u16, max_chars: usize) -> usize {
    let mut length = 0;
    while length < max_chars && *pointer.add(length) != 0 {
        length += 1;
    }
    length
}

/// Local timestamp `YYYYmmdd-HHMMSS`, used for screenshot and recording names.
pub fn local_timestamp() -> String {
    // SAFETY: `GetLocalTime` only writes into the provided struct.
    let mut time = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut time);
    }
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

/// Reads the local Windows toggle-key LED state (Num Lock / Caps Lock / Scroll Lock).
pub fn host_lock_state() -> kvm_core::LedState {
    // SAFETY: `GetKeyState` takes only a virtual-key code and reads the thread keyboard state.
    unsafe {
        let mut raw = 0u8;
        if GetKeyState(i32::from(VK_NUMLOCK)) & 1 != 0 {
            raw |= 0b001;
        }
        if GetKeyState(i32::from(VK_CAPITAL)) & 1 != 0 {
            raw |= 0b010;
        }
        if GetKeyState(i32::from(VK_SCROLL)) & 1 != 0 {
            raw |= 0b100;
        }
        kvm_core::LedState::from_raw(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_has_the_expected_shape() {
        let stamp = local_timestamp();
        assert_eq!(stamp.len(), 15, "{stamp}");
        assert!(stamp.contains('-'), "{stamp}");
    }

    #[test]
    fn utf16_length_stops_at_the_terminator() {
        let units = [b'a' as u16, b'b' as u16, 0, b'c' as u16];
        assert_eq!(unsafe { utf16_length(units.as_ptr(), units.len()) }, 2);
    }

    #[test]
    fn utf16_length_never_reads_past_an_unterminated_block() {
        let units = [b'a' as u16, b'b' as u16];
        assert_eq!(unsafe { utf16_length(units.as_ptr(), units.len()) }, 2);
        assert_eq!(unsafe { utf16_length(units.as_ptr(), 0) }, 0);
    }

    #[test]
    fn dib_v3_builder_flips_rows_bottom_up_and_converts_rgb_to_bgra() {
        // 2x2 image:
        // row 0 (top):    red (255,0,0), green (0,255,0)
        // row 1 (bottom): blue (0,0,255), white (255,255,255)
        let rgb = [
            255, 0, 0, 0, 255, 0, // top
            0, 0, 255, 255, 255, 255, // bottom
        ];
        let dib = build_dib_v3_bgra(2, 2, &rgb).expect("dib");
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        // Bottom row comes first in DIB: blue -> [255, 0, 0, 255], white -> [255, 255, 255, 255]
        assert_eq!(&dib[40..44], &[255, 0, 0, 255]);
        assert_eq!(&dib[44..48], &[255, 255, 255, 255]);
        // Top row comes second: red -> [0, 0, 255, 255], green -> [0, 255, 0, 255]
        assert_eq!(&dib[48..52], &[0, 0, 255, 255]);
        assert_eq!(&dib[52..56], &[0, 255, 0, 255]);
    }
}
