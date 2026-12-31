//! Clipboard reading via Win32 (egui can only write) and local-time helpers.

use std::time::Duration;

use windows_sys::Win32::Foundation::{HANDLE, SYSTEMTIME};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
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

/// Local timestamp `YYYYmmdd-HHMMSS`, used for screenshot names.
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
}
