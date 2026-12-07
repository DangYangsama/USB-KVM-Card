//! Global keyboard capture so system shortcuts cannot escape while the target has control.

use std::mem::size_of;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard};

use egui::Key;
use kvm_ui::CapturedKey;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HID_USAGE_GENERIC_KEYBOARD, HID_USAGE_PAGE_GENERIC,
};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INVALID_WINDOW_HANDLE, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, LLKHF_EXTENDED, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use crate::bus::EventBus;

/// State the hook procedure reads; `None` while the local keyboard is free.
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

struct Shared {
    events: Sender<CapturedKey>,
    wake: EventBus,
    foreground: usize,
    down: [bool; 0x200],
}

/// An installed `WH_KEYBOARD_LL` hook; dropping it releases the keyboard.
pub struct KeyboardCapture {
    hook: usize,
}

impl KeyboardCapture {
    /// Captures keys only while the foreground window keeps the focus.
    pub fn install(events: Sender<CapturedKey>, bus: EventBus) -> Result<Self, u32> {
        release_raw_keyboard_input()?;
        // SAFETY: no pointer arguments.
        let mut foreground = unsafe { GetForegroundWindow() };
        if foreground.is_null() {
            // SAFETY: no pointer arguments.
            foreground = unsafe { GetActiveWindow() };
        }
        if foreground.is_null() {
            return Err(ERROR_INVALID_WINDOW_HANDLE);
        }
        *lock() = Some(Shared {
            events,
            wake: bus,
            foreground: foreground as usize,
            down: [false; 0x200],
        });
        // SAFETY: `procedure` stays valid for the lifetime of the process.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(procedure), module, 0) };
        if hook.is_null() {
            *lock() = None;
            // SAFETY: no pointer arguments.
            return Err(unsafe { GetLastError() });
        }
        Ok(Self {
            hook: hook as usize,
        })
    }
}

impl Drop for KeyboardCapture {
    fn drop(&mut self) {
        // SAFETY: the handle came from `SetWindowsHookExW` and is released once.
        unsafe {
            UnhookWindowsHookEx(self.hook as *mut core::ffi::c_void);
        }
        *lock() = None;
    }
}

fn lock() -> MutexGuard<'static, Option<Shared>> {
    SHARED.lock().unwrap_or_else(|error| error.into_inner())
}

/// winit registers raw keyboard input, which makes Windows skip low-level hooks in front.
fn release_raw_keyboard_input() -> Result<(), u32> {
    let device = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_KEYBOARD,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: std::ptr::null_mut(),
    };
    // SAFETY: one valid descriptor; `RIDEV_REMOVE` requires a null target.
    let registered =
        unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    if registered == 0 {
        // SAFETY: no pointer arguments.
        return Err(unsafe { GetLastError() });
    }
    Ok(())
}

unsafe extern "system" fn procedure(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: `lparam` is a `KBDLLHOOKSTRUCT` when `code` is `HC_ACTION`.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let released = matches!(wparam as u32, WM_KEYUP | WM_SYSKEYUP);
        let extended = info.flags & LLKHF_EXTENDED != 0;
        if (pressed || released)
            && key_for(info.scanCode, extended).is_some_and(|key| {
                let slot = (info.scanCode & 0xff) as usize | if extended { 0x100 } else { 0 };
                deliver(key, pressed, slot)
            })
        {
            return 1;
        }
    }
    // SAFETY: pass the event to the remaining hooks unchanged.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Forwards one key; returns whether the local desktop was kept from seeing it.
fn deliver(key: Key, pressed: bool, slot: usize) -> bool {
    if slot >= 0x200 {
        return false;
    }
    let mut guard = lock();
    let Some(shared) = guard.as_mut() else {
        return false;
    };
    // SAFETY: no pointer arguments; a popup or another window keeps its own keys.
    let foreground = unsafe { GetForegroundWindow() } as usize;
    if pressed && foreground != shared.foreground {
        return false;
    }
    // A release of a key whose press we swallowed must still reach the target.
    if !pressed && !shared.down[slot] {
        return false;
    }
    let repeat = pressed && shared.down[slot];
    shared.down[slot] = pressed;
    let wake = shared.wake.clone();
    let sent = shared
        .events
        .send(CapturedKey {
            key,
            pressed,
            repeat,
        })
        .is_ok();
    drop(guard);
    if sent {
        wake.wake();
    }
    sent
}

/// Set-1 scan codes with the extended prefix, matching winit's physical-key table.
fn key_for(scan_code: u32, extended: bool) -> Option<Key> {
    let scan = scan_code | if extended { 0xe000 } else { 0 };
    Some(match scan {
        0x01 => Key::Escape,
        0x02 => Key::Num1,
        0x03 => Key::Num2,
        0x04 => Key::Num3,
        0x05 => Key::Num4,
        0x06 => Key::Num5,
        0x07 => Key::Num6,
        0x08 => Key::Num7,
        0x09 => Key::Num8,
        0x0a => Key::Num9,
        0x0b => Key::Num0,
        0x0c => Key::Minus,
        0x0d => Key::Equals,
        0x0e => Key::Backspace,
        0x0f => Key::Tab,
        0x10 => Key::Q,
        0x11 => Key::W,
        0x12 => Key::E,
        0x13 => Key::R,
        0x14 => Key::T,
        0x15 => Key::Y,
        0x16 => Key::U,
        0x17 => Key::I,
        0x18 => Key::O,
        0x19 => Key::P,
        0x1a => Key::OpenBracket,
        0x1b => Key::CloseBracket,
        0x1c => Key::Enter,
        0x1d => Key::ControlLeft,
        0x1e => Key::A,
        0x1f => Key::S,
        0x20 => Key::D,
        0x21 => Key::F,
        0x22 => Key::G,
        0x23 => Key::H,
        0x24 => Key::J,
        0x25 => Key::K,
        0x26 => Key::L,
        0x27 => Key::Semicolon,
        0x28 => Key::Quote,
        0x29 => Key::Backtick,
        0x2a => Key::ShiftLeft,
        0x2b => Key::Backslash,
        0x2c => Key::Z,
        0x2d => Key::X,
        0x2e => Key::C,
        0x2f => Key::V,
        0x30 => Key::B,
        0x31 => Key::N,
        0x32 => Key::M,
        0x33 => Key::Comma,
        0x34 => Key::Period,
        0x35 => Key::Slash,
        0x36 => Key::ShiftRight,
        0x38 => Key::AltLeft,
        0x39 => Key::Space,
        0x3a => Key::CapsLock,
        0x3b => Key::F1,
        0x3c => Key::F2,
        0x3d => Key::F3,
        0x3e => Key::F4,
        0x3f => Key::F5,
        0x40 => Key::F6,
        0x41 => Key::F7,
        0x42 => Key::F8,
        0x43 => Key::F9,
        0x44 => Key::F10,
        0x45 => Key::Pause,
        0x46 => Key::ScrollLock,
        0x47 => Key::Num7,
        0x48 => Key::Num8,
        0x49 => Key::Num9,
        0x4a => Key::Minus,
        0x4b => Key::Num4,
        0x4c => Key::Num5,
        0x4d => Key::Num6,
        0x4e => Key::Plus,
        0x4f => Key::Num1,
        0x50 => Key::Num2,
        0x51 => Key::Num3,
        0x52 => Key::Num0,
        0x54 => Key::PrintScreen,
        0x56 => Key::IntlBackslash,
        0x57 => Key::F11,
        0x58 => Key::F12,
        0x5b => Key::SuperLeft,
        0x5c => Key::SuperRight,
        0x5d => Key::Menu,
        0x64 => Key::F13,
        0x65 => Key::F14,
        0x66 => Key::F15,
        0x67 => Key::F16,
        0x68 => Key::F17,
        0x69 => Key::F18,
        0x6a => Key::F19,
        0x6b => Key::F20,
        0x6c => Key::F21,
        0x6d => Key::F22,
        0x6e => Key::F23,
        0x76 => Key::F24,
        0xe01c => Key::Enter,
        0xe01d => Key::ControlRight,
        0xe035 => Key::Slash,
        0xe037 => Key::PrintScreen,
        0xe038 => Key::AltRight,
        0xe045 => Key::NumLock,
        0xe046 => Key::Pause,
        0xe047 => Key::Home,
        0xe048 => Key::ArrowUp,
        0xe049 => Key::PageUp,
        0xe04b => Key::ArrowLeft,
        0xe04d => Key::ArrowRight,
        0xe04f => Key::End,
        0xe050 => Key::ArrowDown,
        0xe051 => Key::PageDown,
        0xe052 => Key::Insert,
        0xe053 => Key::Delete,
        0xe05b => Key::SuperLeft,
        0xe05c => Key::SuperRight,
        0xe05d => Key::Menu,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_codes_map_to_physical_positions() {
        assert_eq!(key_for(0x12, false), Some(Key::E));
        assert_eq!(key_for(0x1e, false), Some(Key::A));
        assert_eq!(key_for(0x02, false), Some(Key::Num1));
        assert_eq!(key_for(0x0b, false), Some(Key::Num0));
        assert_eq!(key_for(0x56, false), Some(Key::IntlBackslash));
        assert_eq!(key_for(0x58, false), Some(Key::F12));
    }

    #[test]
    fn windows_keys_keep_their_side() {
        assert_eq!(key_for(0x5b, true), Some(Key::SuperLeft));
        assert_eq!(key_for(0x5c, true), Some(Key::SuperRight));
        assert_eq!(key_for(0x38, false), Some(Key::AltLeft));
        assert_eq!(key_for(0x38, true), Some(Key::AltRight));
    }

    #[test]
    fn windows_keys_without_the_extended_bit_are_still_captured() {
        assert_eq!(key_for(0x5b, false), Some(Key::SuperLeft));
        assert_eq!(key_for(0x5c, false), Some(Key::SuperRight));
    }

    #[test]
    fn extended_and_plain_variants_do_not_alias() {
        assert_eq!(key_for(0x47, false), Some(Key::Num7));
        assert_eq!(key_for(0x47, true), Some(Key::Home));
        assert_eq!(key_for(0x45, false), Some(Key::Pause));
        assert_eq!(key_for(0x45, true), Some(Key::NumLock));
    }

    #[test]
    fn unsupported_keys_stay_local() {
        assert_eq!(key_for(0x37, false), None);
        assert_eq!(key_for(0x53, false), None);
    }
}
